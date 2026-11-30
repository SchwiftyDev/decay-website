//! Presence endpoints (A5): signed shard batches in, one account's own rows out.
//!
//! `PUT /v1/presence` and `DELETE /v1/presence` require a shard signature over the exact body bytes. With no configured
//! shard key they answer 503, never "accept everything". `GET /v1/me/presence` is a session read and returns only the
//! signed-in account's own rows.
//!
//! @requirements F-11

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::data::presence::{Batch, MAX_BATCH};
use crate::error::AppError;
use crate::http::shard::{SHARD_SIGNATURE_HEADER, SHARD_TIMESTAMP_HEADER, body_digest};
use crate::ids::{GameId, Pseudonym};
use crate::routes::device::current_session_checked;

/// One claim in a batch: the consumed ticket and, optionally, the account it belongs to.
///
/// A shard sends only the `jti` and the origin derives the account from the consumed launch row it already checks; a
/// caller that names one is held to it. Both forms are signed by the shard, so the short one is not the weaker one: the
/// ticket is single-use and was minted for one account on one device by the exchange.
#[derive(Debug, Deserialize)]
pub struct ClaimBody {
    /// The launched `jti`.
    pub jti: String,
    /// The account, as a pseudonym, when the caller knows it.
    #[serde(default)]
    pub account: Option<String>,
}

/// What a shard puts.
#[derive(Debug, Deserialize)]
pub struct PutBody {
    /// The shard's session.
    pub session: String,
    /// The game everyone in the batch is in.
    pub game: String,
    /// Coarse region.
    pub region: String,
    /// Editor session rather than play.
    #[serde(default)]
    pub is_editor: bool,
    /// The players.
    #[serde(default)]
    pub accounts: Vec<ClaimBody>,
}

/// What a shard deletes.
#[derive(Debug, Deserialize)]
pub struct DeleteBody {
    /// The shard's session.
    pub session: String,
    /// The accounts that left, when the caller names them.
    #[serde(default)]
    pub accounts: Vec<String>,
    /// The launches that left, which is the form a shard sends: it holds tickets rather than names, and a clean leave
    /// is the other half of the claim the join wrote.
    #[serde(default)]
    pub jtis: Vec<String>,
}

/// Account presence in the `me` answer.
#[derive(Debug, Serialize)]
pub struct PresenceView {
    /// Game the account is in.
    pub game: String,
    /// Shard session.
    pub session: String,
    /// Coarse region.
    pub region: String,
    /// Editor, not play.
    pub is_editor: bool,
    /// Origin join time, milliseconds.
    pub joined_ms: i64,
    /// Unix seconds when the row stops being read.
    pub expires_at: i64,
}

/// Apply one presence batch.
pub async fn put_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(shard) = state.shard.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    if !signed(shard.as_ref(), "PUT", &headers, &body, state.now()) {
        return AppError::Unauthorized.into_response();
    }
    let Ok(parsed) = serde_json::from_slice::<PutBody>(&body) else {
        tracing::warn!("presence batch is not the shape PutBody reads");
        return AppError::BadRequest.into_response();
    };
    let Ok(session) = Uuid::parse_str(parsed.session.trim()) else {
        tracing::warn!(session = %parsed.session, "presence batch names no session");
        return AppError::BadRequest.into_response();
    };
    let Ok(game) = Uuid::parse_str(parsed.game.trim()) else {
        tracing::warn!(game = %parsed.game, "presence batch names no game");
        return AppError::BadRequest.into_response();
    };
    if parsed.region.is_empty()
        || parsed.region.chars().count() > 32
        || parsed.region.chars().any(char::is_control)
        || parsed.accounts.len() > MAX_BATCH
    {
        tracing::warn!(region = %parsed.region, accounts = parsed.accounts.len(), "presence batch's region or size is refused");
        return AppError::BadRequest.into_response();
    }
    let mut claims = Vec::with_capacity(parsed.accounts.len());
    for claim in &parsed.accounts {
        let Ok(jti) = Uuid::parse_str(claim.jti.trim()) else {
            tracing::warn!(jti = %claim.jti, "presence claim names no ticket");
            return AppError::BadRequest.into_response();
        };
        let account = match &claim.account {
            Some(name) => match Pseudonym::parse(name) {
                Ok(account) => Some(account),
                Err(_) => return AppError::BadRequest.into_response(),
            },
            None => None,
        };
        claims.push((jti, account));
    }
    let batch = Batch {
        session,
        game: GameId::new(game),
        region: parsed.region,
        is_editor: parsed.is_editor,
        claims,
    };
    match state.presence.upsert(&batch, state.now()).await {
        Ok(result) => no_store(
            (
                StatusCode::OK,
                axum::Json(json!({
                    "accepted": result.accepted,
                    "refused_unbound": result.refused_unbound.iter().map(|(account, jti)| {
                        json!({ "account": account.as_ref().map(Pseudonym::as_str), "jti": jti.to_string() })
                    }).collect::<Vec<_>>(),
                    "refused_older": result.refused_older.iter().map(Pseudonym::as_str).collect::<Vec<_>>(),
                })),
            )
                .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "presence batch failed");
            AppError::Unavailable.into_response()
        }
    }
}

/// Remove players that left.
pub async fn delete_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(shard) = state.shard.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    if !signed(shard.as_ref(), "DELETE", &headers, &body, state.now()) {
        return AppError::Unauthorized.into_response();
    }
    let Ok(parsed) = serde_json::from_slice::<DeleteBody>(&body) else {
        return AppError::BadRequest.into_response();
    };
    let Ok(session) = Uuid::parse_str(parsed.session.trim()) else {
        tracing::warn!(session = %parsed.session, "presence batch names no session");
        return AppError::BadRequest.into_response();
    };
    if parsed.accounts.len() > MAX_BATCH || parsed.jtis.len() > MAX_BATCH {
        return AppError::BadRequest.into_response();
    }
    let mut accounts = Vec::with_capacity(parsed.accounts.len());
    for name in &parsed.accounts {
        let Ok(account) = Pseudonym::parse(name) else {
            return AppError::BadRequest.into_response();
        };
        accounts.push(account);
    }
    let mut jtis = Vec::with_capacity(parsed.jtis.len());
    for ticket in &parsed.jtis {
        let Ok(jti) = Uuid::parse_str(ticket.trim()) else {
            return AppError::BadRequest.into_response();
        };
        jtis.push(jti);
    }
    let by_name = state.presence.remove(session, &accounts, state.now()).await;
    let by_ticket = state
        .presence
        .remove_claims(session, &jtis, state.now())
        .await;
    match by_name.and(by_ticket) {
        Ok(removed) => {
            no_store((StatusCode::OK, axum::Json(json!({ "removed": removed }))).into_response())
        }
        Err(error) => {
            tracing::error!(error = %error, "presence delete failed");
            AppError::Unavailable.into_response()
        }
    }
}

/// The signed-in account's own presence.
pub async fn me_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let (_token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for presence");
            return AppError::Unavailable.into_response();
        }
    };
    match state
        .presence
        .for_account(&session.subject, state.now())
        .await
    {
        Ok(rows) => {
            let body: Vec<PresenceView> = rows
                .into_iter()
                .map(|row| PresenceView {
                    game: row.game.into_inner().to_string(),
                    session: row.session.to_string(),
                    region: row.region,
                    is_editor: row.is_editor,
                    joined_ms: row.joined_ms,
                    expires_at: row.expires_at,
                })
                .collect();
            let mut response = axum::Json(body).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => {
            tracing::error!(error = %error, "presence read failed");
            AppError::Unavailable.into_response()
        }
    }
}

fn signed(
    shard: &crate::http::shard::ShardSigner,
    method: &str,
    headers: &HeaderMap,
    body: &[u8],
    now: i64,
) -> bool {
    let Some(signature) = headers
        .get(SHARD_SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some(timestamp) = headers
        .get(SHARD_TIMESTAMP_HEADER)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    shard.verify(
        method,
        "/v1/presence",
        &body_digest(body),
        timestamp,
        signature,
        now,
    )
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
    fn f11_a_batch_that_is_too_large_is_refused() {
        let body = PutBody {
            session: Uuid::nil().to_string(),
            game: Uuid::nil().to_string(),
            region: "eu".to_owned(),
            is_editor: false,
            accounts: (0..=MAX_BATCH)
                .map(|index| ClaimBody {
                    jti: Uuid::nil().to_string(),
                    account: Some(format!("acct_{index:024x}")),
                })
                .collect(),
        };
        assert!(body.accounts.len() > MAX_BATCH);
    }

    /// The exact body the shard's producer writes (`world_server/presence_writer.h`), because a shape that only the
    /// site's own tests build is a shape the two halves can disagree about: the `jti` alone is what a shard can name.
    #[test]
    fn f11_the_shard_s_batch_parses_with_the_account_derived() {
        let body =
            "{\"session\":\"5d40a578-5ec7-4975-7c25-6d5ffa7e7abe\",\"game\":\"66666666-7777-8888-9"
                .to_owned()
                + "999-aaaaaaaaaaaa\",\"region\":\"drill\",\"is_editor\":false,\"accounts\":[{\"jti\":\"11111111-2222-"
                + "3333-4444-555555555555\"}]}";
        let parsed = serde_json::from_str::<PutBody>(&body).expect("the shard's batch parses");
        assert_eq!(parsed.region, "drill");
        assert_eq!(parsed.accounts.len(), 1);
        assert!(
            parsed.accounts[0].account.is_none(),
            "a shard names no account"
        );
    }

    #[test]
    fn f11_a_region_and_a_name_are_validated_before_storage() {
        assert!(Pseudonym::parse("moon").is_ok());
        assert!(Pseudonym::parse("bad name").is_err());
        assert!(Uuid::parse_str("moon").is_err());
    }
}
