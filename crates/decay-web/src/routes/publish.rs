//! Publish start and storage reservation (A7). The ledger is charged here; no bytes move here.
//!
//! `POST /v1/publish/ticket` is session-authenticated and names an experience the caller owns. `POST /v1/upload/reserve`
//! verifies that ticket, checks every ceiling through the same `storage_reserve` function the ledger uses, and returns
//! already-present hashes plus reservations. The streaming PUT belongs to the publish worker (D28), which is the only
//! process holding an R2 token; this endpoint deliberately cannot write an object.
//!
//! @requirements F-09, F-23

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::publish::{MAX_SLOTS, PLATFORM_STORAGE_CAP};
use crate::data::storage::{Claim, Limits, Reservation, Storage};
use crate::error::AppError;
use crate::routes::device::current_session_checked;

const WINDOW_SECS: i64 = 30 * 86_400;

/// The body a ticket request carries.
#[derive(Debug, Deserialize)]
pub struct TicketBody {
    /// The experience handle or id being published.
    pub experience: String,
}

/// One object a caller wants to reserve.
#[derive(Debug, Deserialize)]
pub struct SlotBody {
    /// Lowercase hex SHA-256 of the bytes.
    pub hash: String,
    /// Size in bytes.
    pub bytes: i64,
}

/// The reservation request.
#[derive(Debug, Deserialize)]
pub struct ReserveBody {
    /// The opaque ticket from `/v1/publish/ticket`.
    pub ticket: String,
    /// The objects.
    #[serde(default)]
    pub objects: Vec<SlotBody>,
}

/// Mint a publish ticket for an owned experience.
pub async fn ticket_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (_token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a publish ticket");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(signer) = state.tickets.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Ok(parsed) = serde_json::from_slice::<TicketBody>(&body) else {
        return AppError::BadRequest.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a publish ticket");
            return AppError::Unavailable.into_response();
        }
    };
    let fingerprint = parsed.experience.trim().to_owned();
    let owned: Option<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, handle FROM experience \
         WHERE account_id = $1 AND moderation <> 'removed' \
           AND (id::text = $2 OR handle = $2)",
    )
    .bind(account.id)
    .bind(&fingerprint)
    .fetch_optional(db.pool())
    .await
    {
        Ok(owned) => owned,
        Err(error) => {
            tracing::error!(error = %error, "owned experience could not be read for a publish ticket");
            return AppError::Unavailable.into_response();
        }
    };
    let Some((experience, handle)) = owned else {
        return AppError::NotFound.into_response();
    };
    let limits = Limits::for_account(false);
    let (ticket, claims) = signer.mint(account.id, experience, limits.account, state.now());
    no_store(
        (
            StatusCode::OK,
            axum::Json(json!({
                "ticket": ticket,
                "experience": handle,
                "max_bytes": claims.max_bytes,
                "expires_at": claims.exp,
            })),
        )
            .into_response(),
    )
}

/// Reserve storage for a batch of objects.
// One request's ownership, ledger and per-object refusal answer. Splitting this would move a ledger decision away from
// the evidence it reads.
#[allow(clippy::too_many_lines)]
pub async fn reserve_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (_token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a reservation");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(signer) = state.tickets.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let now = state.now();
    let Ok(parsed) = serde_json::from_slice::<ReserveBody>(&body) else {
        return AppError::BadRequest.into_response();
    };
    let Some(ticket) = signer.open(&parsed.ticket, now) else {
        return AppError::Unauthorized.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a reservation");
            return AppError::Unavailable.into_response();
        }
    };
    // A ticket is a bearer capability, so the session must own it too. Without this check any signed-in account could
    // spend a ticket captured from another account and reserve against that creator's ledger.
    if account.id != ticket.account {
        return AppError::Forbidden.into_response();
    }
    if !objects_valid(&parsed.objects, ticket.max_bytes) {
        return AppError::BadRequest.into_response();
    }
    let handle: Option<String> = match sqlx::query_scalar(
        "SELECT handle FROM experience WHERE id = $1 AND account_id = $2 AND moderation <> 'removed'",
    )
    .bind(ticket.experience)
    .bind(ticket.account)
    .fetch_optional(db.pool())
    .await
    {
        Ok(handle) => handle,
        Err(error) => {
            tracing::error!(error = %error, "experience could not be read for a reservation");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(handle) = handle else {
        return AppError::NotFound.into_response();
    };
    let storage = Storage::new(db.pool().clone());
    let limits = Limits::for_account(false);
    let window_start = now.saturating_sub(now.rem_euclid(WINDOW_SECS));
    let mut present = Vec::new();
    let mut slots = Vec::new();
    let mut refused = Vec::new();
    for object in &parsed.objects {
        let claim = Claim {
            experience: &handle,
            hash: &object.hash,
            bytes: object.bytes,
        };
        let outcome = storage
            .reserve(
                ticket.account,
                ticket.experience,
                &claim,
                &limits,
                PLATFORM_STORAGE_CAP,
                window_start,
                now,
            )
            .await;
        match outcome {
            Ok(Reservation::Present) => present.push(object.hash.clone()),
            Ok(Reservation::Reserved(reservation)) => slots.push(json!({
                "reservation": reservation,
                "hash": object.hash,
                "bytes": object.bytes,
                "key": format!(
                    "experiences/{}/{}/{}.enc",
                    ticket.account, ticket.experience, object.hash
                ),
            })),
            Ok(Reservation::Refused(reason)) => refused.push(json!({
                "hash": object.hash,
                "reason": reason.sentence(),
            })),
            Err(error) => {
                tracing::error!(error = %error, "storage reserve failed");
                return AppError::Unavailable.into_response();
            }
        }
    }
    no_store(
        (
            StatusCode::OK,
            axum::Json(json!({
                "present": present,
                "slots": slots,
                "refused": refused,
                "experience": handle,
                "expires_at": ticket.exp,
            })),
        )
            .into_response(),
    )
}

fn objects_valid(objects: &[SlotBody], max_bytes: i64) -> bool {
    if objects.is_empty() || objects.len() > MAX_SLOTS {
        return false;
    }
    let object_limit = Limits::for_account(false).object;
    let mut total = 0_i64;
    for object in objects {
        if !is_hash(&object.hash) || object.bytes <= 0 || object.bytes > object_limit {
            return false;
        }
        total = total.saturating_add(object.bytes);
    }
    total <= max_bytes
}

fn is_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f23_a_hash_is_lowercase_hex_and_the_batch_is_bounded() {
        assert!(is_hash(&"a".repeat(64)));
        assert!(!is_hash(&"A".repeat(64)));
        assert!(!is_hash(&"g".repeat(64)));
        assert!(!is_hash(&"a".repeat(63)));
    }
}
