//! Friends (D9): the list, requests, accept and remove.
//!
//! Every write is a session-bound form POST with the CSRF token, and every read is the signed-in account's own rows.
//! The page is the same document for `/friends` and `/friends/requests`: one list of friends and one list of waiting
//! requests, because a person deciding whether to accept somebody needs to see both.
//!
//! @requirements F-11

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::session::{Session, SessionToken};
use crate::data::accounts::Accounts;
use crate::data::friends::{AcceptOutcome, Friend, Friends, RequestOutcome};
use crate::error::AppError;
use crate::i18n::Locale;
use crate::routes::device::{current_session_checked, locale as request_locale};
use crate::templates::{FriendRow, FriendsView, friends_page};

/// Query values the page reads.
#[derive(Debug, Deserialize)]
pub struct FriendsQuery {
    /// What the redirect after a write is reporting.
    notice: Option<String>,
}

/// The form that asks somebody by handle.
#[derive(Debug, Deserialize)]
pub struct AddForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The handle being asked.
    pub handle: String,
}

/// The form that names one other account.
#[derive(Debug, Deserialize)]
pub struct AccountForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The other account.
    pub account: String,
}

/// The friends page.
pub async fn friends_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FriendsQuery>,
) -> Response {
    let locale = request_locale(&state, &headers);
    let Some((token, session)) = signed_in(&state, &headers).await else {
        return Redirect::to("/login").into_response();
    };
    let Some(account) = account_id(&state, &session).await else {
        return Redirect::to("/login").into_response();
    };
    let message = query
        .notice
        .as_deref()
        .and_then(|notice| notice_message(&state, locale, notice));
    render(&state, locale, &token, account, message, StatusCode::OK).await
}

/// The requests page is the friends page: accepting is done next to the list it adds to.
pub async fn requests_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = request_locale(&state, &headers);
    let Some((token, session)) = signed_in(&state, &headers).await else {
        return Redirect::to("/login").into_response();
    };
    let Some(account) = account_id(&state, &session).await else {
        return Redirect::to("/login").into_response();
    };
    render(&state, locale, &token, account, None, StatusCode::OK).await
}

/// Ask somebody by handle.
pub async fn request_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<AddForm>,
) -> Response {
    let locale = request_locale(&state, &headers);
    let Some((token, session)) = signed_in(&state, &headers).await else {
        return Redirect::to("/login").into_response();
    };
    let Some(account) = account_id(&state, &session).await else {
        return Redirect::to("/login").into_response();
    };
    // Forbidden, not a redirect. `http::csrf` documents a missing or mismatched token as a
    // forbidden response, and every other mutating handler returns 403 through that guard;
    // these three were the only ones that answered a CSRF failure with a 302 to `/friends`,
    // which reads as success to a client that does not follow the hop.
    if !csrf_ok(&state, &token, &form.csrf_token) {
        return AppError::Forbidden.into_response();
    }
    let handle = form.handle.trim().trim_start_matches('@').to_lowercase();
    let Some(store) = store(&state) else {
        return AppError::Unavailable.into_response();
    };
    let outcome = match store.request(account, &handle, state.now()).await {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::error!(error = %error, "friend request failed");
            return AppError::Unavailable.into_response();
        }
    };
    match outcome {
        RequestOutcome::Pending => Redirect::to("/friends?notice=sent").into_response(),
        RequestOutcome::Accepted => Redirect::to("/friends?notice=accepted").into_response(),
        RequestOutcome::AlreadyFriends => Redirect::to("/friends?notice=already").into_response(),
        RequestOutcome::AlreadyPending => Redirect::to("/friends?notice=pending").into_response(),
        RequestOutcome::UnknownHandle => {
            let message = state.i18n.t(locale, "friends.unknown").into_owned();
            render(
                &state,
                locale,
                &token,
                account,
                Some(message),
                StatusCode::BAD_REQUEST,
            )
            .await
        }
        RequestOutcome::SelfRequest => {
            let message = state.i18n.t(locale, "friends.self").into_owned();
            render(
                &state,
                locale,
                &token,
                account,
                Some(message),
                StatusCode::BAD_REQUEST,
            )
            .await
        }
    }
}

/// Accept a request addressed to this account.
pub async fn accept_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<AccountForm>,
) -> Response {
    let Some((token, session)) = signed_in(&state, &headers).await else {
        return Redirect::to("/login").into_response();
    };
    let Some(account) = account_id(&state, &session).await else {
        return Redirect::to("/login").into_response();
    };
    // Forbidden, not a redirect. `http::csrf` documents a missing or mismatched token as a
    // forbidden response, and every other mutating handler returns 403 through that guard;
    // these three were the only ones that answered a CSRF failure with a 302 to `/friends`,
    // which reads as success to a client that does not follow the hop.
    if !csrf_ok(&state, &token, &form.csrf_token) {
        return AppError::Forbidden.into_response();
    }
    let Some(other) = parse_account(&form.account) else {
        return AppError::BadRequest.into_response();
    };
    let Some(store) = store(&state) else {
        return AppError::Unavailable.into_response();
    };
    match store.accept(account, other, state.now()).await {
        Ok(AcceptOutcome::Accepted) => Redirect::to("/friends?notice=accepted").into_response(),
        Ok(AcceptOutcome::Nothing) => Redirect::to("/friends?notice=gone").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "friend accept failed");
            AppError::Unavailable.into_response()
        }
    }
}

/// Remove a friend, withdraw a request or decline one.
pub async fn remove_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<AccountForm>,
) -> Response {
    let Some((token, session)) = signed_in(&state, &headers).await else {
        return Redirect::to("/login").into_response();
    };
    let Some(account) = account_id(&state, &session).await else {
        return Redirect::to("/login").into_response();
    };
    // Forbidden, not a redirect. `http::csrf` documents a missing or mismatched token as a
    // forbidden response, and every other mutating handler returns 403 through that guard;
    // these three were the only ones that answered a CSRF failure with a 302 to `/friends`,
    // which reads as success to a client that does not follow the hop.
    if !csrf_ok(&state, &token, &form.csrf_token) {
        return AppError::Forbidden.into_response();
    }
    let Some(other) = parse_account(&form.account) else {
        return AppError::BadRequest.into_response();
    };
    let Some(store) = store(&state) else {
        return AppError::Unavailable.into_response();
    };
    match store.remove(account, other).await {
        Ok(_) => Redirect::to("/friends?notice=removed").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "friend remove failed");
            AppError::Unavailable.into_response()
        }
    }
}

async fn render(
    state: &AppState,
    locale: Locale,
    token: &SessionToken,
    account: Uuid,
    message: Option<String>,
    status: StatusCode,
) -> Response {
    let Some(store) = store(state) else {
        return AppError::Unavailable.into_response();
    };
    let (friends, incoming) =
        match tokio::try_join!(store.friends(account), store.incoming(account)) {
            Ok(lists) => lists,
            Err(error) => {
                tracing::error!(error = %error, "friends list failed");
                return AppError::Unavailable.into_response();
            }
        };
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), state.now()) else {
        return AppError::Unavailable.into_response();
    };
    let view = FriendsView {
        csrf,
        friends: friends.into_iter().map(row).collect(),
        incoming: incoming.into_iter().map(row).collect(),
        message,
    };
    let page = friends_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    let mut response = (status, Html(page)).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn row(friend: Friend) -> FriendRow {
    FriendRow {
        account: friend.account.to_string(),
        handle: friend.handle.clone(),
        display_name: friend.display_name.unwrap_or(friend.handle),
        user_number: friend.user_number.to_string(),
    }
}

fn store(state: &AppState) -> Option<Friends> {
    state.db.as_ref().map(|db| Friends::new(db.pool().clone()))
}

async fn signed_in(state: &AppState, headers: &HeaderMap) -> Option<(SessionToken, Session)> {
    match current_session_checked(state, headers).await {
        Ok(found) => found,
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for /friends");
            None
        }
    }
}

async fn account_id(state: &AppState, session: &Session) -> Option<Uuid> {
    let db = state.db.as_ref()?;
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => Some(account.id),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for /friends");
            None
        }
    }
}

fn csrf_ok(state: &AppState, token: &SessionToken, presented: &str) -> bool {
    state
        .csrf
        .verify(presented, token.hash().as_bytes(), state.now())
}

fn parse_account(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value.trim()).ok()
}

fn notice_message(state: &AppState, locale: Locale, notice: &str) -> Option<String> {
    let key = match notice {
        "sent" => "friends.sent",
        "accepted" => "friends.accepted",
        "removed" => "friends.removed",
        "already" => "friends.already",
        "pending" => "friends.pending",
        "gone" => "friends.gone",
        _ => return None,
    };
    Some(state.i18n.t(locale, key).into_owned())
}
