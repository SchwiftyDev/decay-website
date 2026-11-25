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

use uuid::Uuid;

use crate::app::AppState;
use crate::data::accounts::{AccountRow, Accounts, check_handle};
use crate::data::catalog::{CatalogQuery, PAGE_LIMIT, PgCatalog};
use crate::data::experiences::PgExperiences;
use crate::data::follows::Follows;
use crate::data::friends::Friends;
use crate::error::AppError;
use crate::routes::device::current_session_checked;
use crate::routes::not_found::not_found_response;
use crate::templates::{
    ProfileActions, ProfileAsset, ProfileDesign, ProfileExperience, ProfilePresence,
    ProfileRelationship, ProfileStats, ProfileTab, profile_page,
};

/// Optional profile tab selection.
#[derive(Debug, Deserialize)]
pub struct ProfileQuery {
    /// The selected tab; unknown values fall back to About.
    tab: Option<String>,
}

/// `/users/me`: send a signed-in person to their own canonical profile.
pub async fn me(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let (_token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return sign_in(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for /users/me");
            return AppError::Unavailable.into_response();
        }
    };
    let account = match account_by_pseudonym(&state, session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return not_found_response(&state, &headers, Some(uri.path())),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for /users/me");
            return AppError::Unavailable.into_response();
        }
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
    let account = match account_by_number(&state, &id).await {
        Ok(Some(account)) => account,
        Ok(None) => return not_found_response(&state, &headers, Some(uri.path())),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a profile redirect");
            return AppError::Unavailable.into_response();
        }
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
    let account = match account_by_number(&state, &id).await {
        Ok(Some(account)) => account,
        Ok(None) => return not_found_response(&state, &headers, Some(uri.path())),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a profile");
            return AppError::Unavailable.into_response();
        }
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
    let signed_in = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten();
    let viewer = match &signed_in {
        Some((_token, session)) => account_by_pseudonym(&state, session.subject.as_str())
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let is_self = viewer
        .as_ref()
        .is_some_and(|viewer| viewer.user_number == account.user_number);
    let counts = counts_of(
        &state,
        account.id,
        account.pseudonym.as_str(),
        viewer.as_ref().map(|viewer| viewer.id),
    )
    .await;
    let design = if tab == ProfileTab::Design {
        ProfileDesign {
            experiences: design_experiences(&state, account.id).await,
            assets: design_assets(&state, account.id, viewer.as_ref().map(|viewer| viewer.id))
                .await,
        }
    } else {
        ProfileDesign::default()
    };
    let actions = actions_of(
        &state,
        signed_in.as_ref().map(|(token, _)| token),
        viewer.as_ref(),
        &account,
        is_self,
    )
    .await;
    // The profile draws the person's look when they have one. A store that cannot answer shows no viewer rather than
    // failing the page: the profile is still the profile without a preview.
    let preview = match state.avatars.load(account.id).await {
        Ok(Some(saved)) => Some(crate::templates::avatar_stage_for(
            &saved.look,
            &state.asset_urls,
        )),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(error = %error, "a profile's look could not be read");
            None
        }
    };
    let page = profile_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        account.user_number,
        display_name,
        handle,
        is_self,
        &counts,
        &actions,
        &design,
        preview.as_ref(),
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

async fn account_by_number(
    state: &AppState,
    raw: &str,
) -> crate::error::Result<Option<AccountRow>> {
    let Some(number) = raw.parse::<i64>().ok().filter(|number| *number > 0) else {
        return Ok(None);
    };
    let Some(db) = state.db.as_ref() else {
        return Ok(None);
    };
    Accounts::new(db.pool().clone())
        .find_by_number(number)
        .await
}

async fn account_by_pseudonym(
    state: &AppState,
    pseudonym: &str,
) -> crate::error::Result<Option<AccountRow>> {
    let Some(db) = state.db.as_ref() else {
        return Ok(None);
    };
    Accounts::new(db.pool().clone())
        .find_by_pseudonym(pseudonym)
        .await
}

/// The owner's published assets, which is what the design tab lists. Without a database the in-memory catalog
/// answers the same query, so a development run shows the same empty state a deployment would.
async fn design_assets(state: &AppState, owner: Uuid, viewer: Option<Uuid>) -> Vec<ProfileAsset> {
    let query = CatalogQuery {
        kind: None,
        search: None,
        owner: Some(owner),
        viewer,
        after: None,
        limit: PAGE_LIMIT,
    };
    let page = if let Some(db) = state.db.as_ref() {
        match PgCatalog::new(db.pool().clone()).page(&query).await {
            Ok(Ok(page)) => page,
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "the profile's assets were refused");
                return Vec::new();
            }
            Err(error) => {
                tracing::error!(error = %error, "the profile's assets could not be read");
                return Vec::new();
            }
        }
    } else {
        match state.catalog.page(&query) {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(error = %error, "the profile's assets were refused");
                return Vec::new();
            }
        }
    };
    page.items
        .into_iter()
        .map(|asset| ProfileAsset {
            title: asset.title,
            href: format!("/catalog/{}", asset.id),
            kind: asset.kind,
            version: asset.current_version,
            price: asset.price_debucks,
        })
        .collect()
}

/// The owner's visible experiences, which the design tab lists above the assets. Without a database there are none.
async fn design_experiences(state: &AppState, owner: Uuid) -> Vec<ProfileExperience> {
    let Some(db) = state.db.as_ref() else {
        return Vec::new();
    };
    match PgExperiences::new(db.pool().clone())
        .by_owner(owner, 8)
        .await
    {
        Ok(rows) => rows
            .into_iter()
            .map(|row| ProfileExperience {
                href: format!("/experiences/{}", row.handle),
                published: row.published_ms.map(|ms| {
                    crate::render::civil_date(u64::try_from(ms).unwrap_or(0).saturating_mul(1_000))
                }),
                documents: row.documents,
                handle: row.handle,
            })
            .collect(),
        Err(error) => {
            tracing::error!(error = %error, "the profile's experiences could not be read");
            Vec::new()
        }
    }
}

/// The counts a profile shows, read from the friendship and follow tables. Without a database there is nothing to
/// count, and the page says zero rather than inventing one.
async fn counts_of(
    state: &AppState,
    owner: Uuid,
    owner_name: &str,
    viewer: Option<Uuid>,
) -> ProfileStats {
    let Some(db) = state.db.as_ref() else {
        return ProfileStats::default();
    };
    let friends = Friends::new(db.pool().clone());
    let count = match friends.count(owner).await {
        Ok(count) => count,
        Err(error) => {
            tracing::error!(error = %error, "friend count could not be read for a profile");
            return ProfileStats::default();
        }
    };
    let mutual = match viewer {
        Some(viewer) if viewer != owner => friends.mutual(viewer, owner).await.ok(),
        _ => None,
    };
    let follows = Follows::new(db.pool().clone());
    let followers = follows.followers(owner).await.unwrap_or_else(|error| {
        tracing::error!(error = %error, "follower count could not be read for a profile");
        0
    });
    let following = follows.following(owner).await.unwrap_or_else(|error| {
        tracing::error!(error = %error, "following count could not be read for a profile");
        0
    });
    let presence = presence_of(state, owner_name).await;
    ProfileStats {
        friends: count,
        mutual,
        followers,
        following,
        presence,
    }
}

/// What the owner is doing right now, from live presence rows. A row expires on its own, so an old session does not
/// make a profile claim activity that has stopped.
async fn presence_of(state: &AppState, owner_name: &str) -> ProfilePresence {
    let Ok(account) = crate::ids::Pseudonym::parse(owner_name) else {
        return ProfilePresence::Offline;
    };
    match state.presence.for_account(&account, state.now()).await {
        Ok(rows) if rows.iter().any(|row| row.is_editor) => ProfilePresence::Editing,
        Ok(rows) if !rows.is_empty() => ProfilePresence::Playing,
        Ok(_) => ProfilePresence::Offline,
        Err(error) => {
            tracing::error!(error = %error, "presence could not be read for a profile");
            ProfilePresence::Offline
        }
    }
}

/// What the viewer can do here, as the page needs it: a token for the forms, and the two relationship answers.
async fn actions_of(
    state: &AppState,
    token: Option<&crate::auth::session::SessionToken>,
    viewer: Option<&AccountRow>,
    owner: &AccountRow,
    is_self: bool,
) -> ProfileActions {
    if is_self {
        return ProfileActions {
            relationship: ProfileRelationship::SelfProfile,
            ..ProfileActions::default()
        };
    }
    let Some(token) = token else {
        return ProfileActions::default();
    };
    let csrf = state.csrf.issue(token.hash().as_bytes(), state.now()).ok();
    let Some(viewer) = viewer else {
        return ProfileActions {
            relationship: ProfileRelationship::SignedOut,
            csrf,
            ..ProfileActions::default()
        };
    };
    let (is_friend, request_pending, is_following) = match state.db.as_ref() {
        Some(db) => {
            let friends = Friends::new(db.pool().clone());
            let follows = Follows::new(db.pool().clone());
            (
                friends
                    .is_friend(viewer.id, owner.id)
                    .await
                    .unwrap_or(false),
                friends
                    .has_pending(viewer.id, owner.id)
                    .await
                    .unwrap_or(false),
                follows
                    .is_following(viewer.id, owner.id)
                    .await
                    .unwrap_or(false),
            )
        }
        None => (false, false, false),
    };
    let relationship = if is_friend {
        ProfileRelationship::Friend
    } else if request_pending {
        ProfileRelationship::RequestPending
    } else {
        ProfileRelationship::Stranger
    };
    ProfileActions {
        relationship,
        is_following,
        csrf,
    }
}
