//! Follow and unfollow from a profile (D9).
//!
//! Both are signed-in form posts with the session-bound CSRF token and the owner's number, which the page already
//! shows. The answer is a redirect back to the owner's canonical profile, so a refresh cannot repeat the write and a
//! browser without JavaScript can still do it.
//!
//! @requirements F-11

use axum::extract::{Form, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::session::Session;
use crate::data::accounts::{AccountRow, Accounts};
use crate::data::follows::Follows;
use crate::error::AppError;
use crate::routes::device::current_session_checked;

/// The form a profile's follow button sends.
#[derive(Debug, Deserialize)]
pub struct FollowForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The profile's public number.
    pub number: String,
}

/// Follow the owner of a profile.
pub async fn follow_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<FollowForm>,
) -> Response {
    act(state, headers, form, true).await
}

/// Stop following the owner of a profile.
pub async fn unfollow_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<FollowForm>,
) -> Response {
    act(state, headers, form, false).await
}

async fn act(state: AppState, headers: HeaderMap, form: FollowForm, follow: bool) -> Response {
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Redirect::to("/login").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a follow");
            return AppError::Unavailable.into_response();
        }
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        // Forbidden, not a hop: the refusal has to be visible as one.
        return AppError::Forbidden.into_response();
    }
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let Some(viewer) = viewer_of(&accounts, &session).await else {
        return Redirect::to("/login").into_response();
    };
    let Ok(number) = form.number.trim().parse::<i64>() else {
        return AppError::BadRequest.into_response();
    };
    let owner = match accounts.find_by_number(number).await {
        Ok(Some(owner)) => owner,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "profile owner could not be read for a follow");
            return AppError::Unavailable.into_response();
        }
    };
    let follows = Follows::new(db.pool().clone());
    let result = if follow {
        follows.follow(viewer.id, owner.id, state.now()).await
    } else {
        follows.unfollow(viewer.id, owner.id).await
    };
    match result {
        Ok(_) => redirect_to(&owner),
        Err(error) => {
            tracing::error!(error = %error, "follow write failed");
            AppError::Unavailable.into_response()
        }
    }
}

async fn viewer_of(accounts: &Accounts, session: &Session) -> Option<AccountRow> {
    match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(found) => found,
        Err(error) => {
            tracing::error!(error = %error, "viewer could not be read for a follow");
            None
        }
    }
}

fn redirect_to(owner: &AccountRow) -> Response {
    let target = match owner.handle.as_deref() {
        Some(handle) => format!("/users/{}/{}", owner.user_number, handle),
        None => format!("/users/{}", owner.user_number),
    };
    let mut response = Redirect::to(&target).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}
