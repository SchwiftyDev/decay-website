//! `/v1/me` (A5): the signed-in account's own row, for a page or the launcher.
//!
//! Session only. An editor token is a different credential with its own scope, and handing it this endpoint would let a
//! device read an account's storage with a token that was only meant to authorize an upload. Missing stores answer zero
//! rather than 503: the identity half of the answer is still true without a ledger.
//!
//! @requirements F-11

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::storage::Storage;
use crate::error::AppError;
use crate::routes::device::current_session;

/// The answer to `GET /v1/me`.
#[derive(Debug, Serialize)]
pub struct MeView {
    /// The public pseudonym, which is what the session carries.
    pub pseudonym: String,
    /// The creator handle, when the account has one.
    pub handle: Option<String>,
    /// The name the person chose for their profile, when they have one.
    pub display_name: Option<String>,
    /// Committed bytes.
    pub committed: i64,
    /// Bytes an upload has claimed.
    pub reserved: i64,
    /// How many experiences the account has.
    pub experiences: i64,
    /// Live editor refresh chains.
    pub editors: i64,
}

/// The signed-in account.
pub async fn me_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some((_token, session)) = current_session(&state, &headers).await else {
        return AppError::Unauthorized.into_response();
    };
    let now = state.now();
    let editors = state
        .device_flow
        .chains_for(&session.subject)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, chain)| {
            !chain.revoked
                && now < chain
                    .created_at
                    .saturating_add(crate::auth::device::CHAIN_TTL_SECS)
        })
        .count();
    let mut view = MeView {
        pseudonym: session.subject.as_str().to_owned(),
        handle: None,
        display_name: None,
        committed: 0,
        reserved: 0,
        experiences: 0,
        editors: i64::try_from(editors).unwrap_or(i64::MAX),
    };
    if let Some(db) = state.db.as_ref() {
        let accounts = Accounts::new(db.pool().clone());
        if let Ok(Some(account)) = accounts.find_by_pseudonym(session.subject.as_str()).await {
            view.handle = account.handle;
            view.display_name = account.display_name;
            if let Ok(usage) = Storage::new(db.pool().clone())
                .account_usage(account.id)
                .await
            {
                view.committed = usage.account_committed;
                view.reserved = usage.account_reserved;
                view.experiences = usage.account_experiences;
            }
        }
    }
    let mut response = (StatusCode::OK, axum::Json(view)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
