//! `POST /v1/play` and `POST /v1/play/exchange` (P4, A4).
//!
//! Minting requires a browser session: the code belongs to that account, and the exchange compares it with the
//! redeeming launcher's device chain. A mismatch is refused by name without burning the code, so the rightful owner can
//! still spend it. The reply is `no-store`, because a code in a cache is a code somebody else can spend.
//!
//! The launcher's side of the exchange — turning the accepted intent into a join ticket — belongs to the launcher and
//! the shard, not to the web role, which never holds a platform signing key.
//!
//! @requirements F-08, F-10

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::app::AppState;
use crate::error::AppError;
use crate::http::ApiJson;
use crate::ids::GameId;
use crate::play::{self, Consume, LaunchCode, Origin};
use crate::routes::device::current_session_checked;

/// What the page posts: which game to launch.
#[derive(Debug, Deserialize)]
pub struct PlayRequest {
    /// The game's id, as the market page knows it.
    pub game: String,
}

/// What the page receives. The code is also in the link, and both are shown so a visitor without a launcher can copy it.
#[derive(Debug, Serialize)]
pub struct PlayResponse {
    /// The single-use code, 43 characters.
    pub code: String,
    /// `decay://join?code=…`, exactly.
    pub deep_link: String,
    /// Seconds until the code expires.
    pub expires_in: i64,
    /// The id the page polls to find out what became of the click. It authorises nothing.
    pub attempt: String,
}

/// What a launcher posts to redeem a code: the code, and its device chain's refresh token when it has one.
#[derive(Debug, Deserialize)]
pub struct ExchangeRequest {
    /// The 43-character code from the link.
    pub code: String,
    /// The launcher's device refresh token, which names the account. Absent or empty means "bind this PC": the code
    /// is the proof, because pressing Play in a signed-in browser is the approval.
    #[serde(default)]
    pub refresh_token: Option<String>,
}

/// An accepted exchange. The launcher turns this into a join ticket for its shard.
#[derive(Debug, Serialize)]
pub struct ExchangeResponse {
    /// The game to open.
    pub game: String,
    /// The launch identity the consumed row keeps.
    pub jti: String,
    /// A first refresh token, present only when this exchange bound the device. Same shape as a sign-in's, so the
    /// launcher stores one thing by one code path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// The new chain's id, for a later sign-out that names exactly this device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain: Option<String>,
    /// The account the code belonged to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The creator handle, so the launcher can say who is playing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// The profile display name, when the account has one and no handle exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Where the launcher asks for a seat, when this deployment places through a host authority
    /// (`R-AUTHORITY`, `[authority]` in the settings).
    ///
    /// Absent is the honest answer for a deployment that names no authority: the origin has not placed the player
    /// and cannot pretend to, so the launcher falls back to the destination its own configuration knows. Present is
    /// the endpoint - the creator's gateway - and the launcher mints a device token for it and writes the join file;
    /// the origin still holds no seat and mints no ticket.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authority: Option<AuthorityBody>,
}

/// A host authority, as the launcher reads it: the same two words the settings name.
#[derive(Debug, Serialize)]
pub struct AuthorityBody {
    /// `gateway` today. The launcher refuses a kind it does not know rather than guessing at an address's meaning.
    pub kind: &'static str,
    /// `a.b.c.d:port`.
    pub url: String,
}

/// The authority this deployment names, if any. Read from settings rather than from the request: which host a
/// player is sent to is the deployment's fact, never the page's.
fn authority_body(state: &AppState) -> Option<AuthorityBody> {
    state.settings.authority.as_ref().map(|authority| {
        let kind = match authority.kind {
            crate::config::AuthorityKind::Gateway => "gateway",
        };
        AuthorityBody {
            kind,
            url: authority.url.clone(),
        }
    })
}

/// A named refusal, so a launcher can tell "wrong account" from "expired".
#[derive(Debug, Serialize)]
pub struct RefusalBody {
    /// `mismatch`, `expired` or `unknown`.
    pub status: &'static str,
    /// One sentence, safe to log.
    pub reason: &'static str,
}

/// Mint one launch for the signed-in account.
pub async fn play_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<PlayRequest>,
) -> Response {
    let (_token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return no_store(StatusCode::UNAUTHORIZED.into_response()),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a launch");
            return AppError::Unavailable.into_response();
        }
    };
    let Ok(game) = Uuid::parse_str(body.game.trim()) else {
        return AppError::BadRequest.into_response();
    };
    // A launch code is a promise that something can be opened. A UUID that names no offered game is refused
    // here rather than after the browser has already handed it to a launcher. Only `visible` is offered; `hidden` is a
    // takedown in progress and `removed` does not exist.
    if let Some(db) = state.db.as_ref() {
        let playable = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM game WHERE id = $1 AND moderation = 'visible')",
        )
        .bind(game)
        .fetch_one(db.pool())
        .await;
        match playable {
            Ok(true) => {}
            Ok(false) => return AppError::NotFound.into_response(),
            Err(error) => {
                tracing::error!(error = %error, "game could not be read for launch");
                return AppError::Unavailable.into_response();
            }
        }
    }
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        tracing::error!("server.base_url is not a usable launch origin");
        return AppError::Unavailable.into_response();
    };
    if let Some(refusal) = admit_launch(&state, &session.subject).await {
        return refusal;
    }
    match play::mint(
        state.launch_codes.as_ref(),
        GameId::new(game),
        session.subject,
        &origin,
        state.now(),
    )
    .await
    {
        Ok(ticket) => {
            // Recorded before the page is told about it: a page that polls an id the origin does not know yet
            // would read `unknown` and offer to install Decay to someone who has just that second installed it.
            if let Err(error) = state.launch_attempts.issue(&ticket, state.now()) {
                tracing::error!(error = %error, "launch attempt could not be recorded");
                return AppError::Unavailable.into_response();
            }
            let body = Json(PlayResponse {
                code: ticket.code.expose().to_owned(),
                deep_link: ticket.deep_link(),
                expires_in: play::TICKET_TTL_SECS,
                attempt: ticket.attempt.clone(),
            });
            no_store(body.into_response())
        }
        Err(error) => {
            tracing::error!(error = %error, "launch ticket could not be minted");
            AppError::Unavailable.into_response()
        }
    }
}

/// Redeem one launch code with a launcher's device chain.
pub async fn exchange_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<ExchangeRequest>,
) -> Response {
    let Ok(code) = LaunchCode::parse(body.code.trim()) else {
        return AppError::BadRequest.into_response();
    };
    let now = state.now();
    // No chain in the request is the player's half of the handshake, not a malformed one: a PC that has never signed
    // in clicks Play, and the click itself is the approval. See `bind_and_exchange`.
    if body
        .refresh_token
        .as_deref()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return bind_and_exchange(&state, &code, now).await;
    }
    let account = match state
        .device_flow
        .account_for_token(
            body.refresh_token.as_deref().unwrap_or_default().trim(),
            now,
        )
        .await
    {
        Ok(Some(account)) => account,
        Ok(None) => return no_store(StatusCode::UNAUTHORIZED.into_response()),
        Err(error) => {
            tracing::error!(error = %error, "launcher chain could not be read for exchange");
            return AppError::Unavailable.into_response();
        }
    };
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        return AppError::Unavailable.into_response();
    };
    // The account the chain names is known before a code is spent, so the quota can answer without costing the
    // launcher its code. Six seconds is one token of ten a minute: the shortest honest wait.
    if !state.exchange_quota.admit(&account, now) {
        if let Some(metrics) = &state.metrics {
            metrics.rate_limited();
        }
        tracing::warn!("exchange quota refused a launcher");
        return AppError::TooManyRequests {
            retry_after_secs: 6,
        }
        .into_response();
    }
    match state
        .launch_codes
        .consume(&code, &origin, &account, now)
        .await
    {
        Ok(Consume::Consumed(intent)) => {
            // The page's half of the same fact: the code was taken, so the panel stops saying "opening Decay".
            // A failure here is logged and does not fail the launch — the launch already happened.
            if let Err(error) =
                state
                    .launch_attempts
                    .report_by_code(&code, play::LaunchStatus::Redeemed, now)
            {
                tracing::warn!(error = %error, "a redeemed launch could not be marked on its attempt");
            }
            no_store(
                Json(ExchangeResponse {
                    game: intent.game.into_inner().to_string(),
                    jti: intent.jti.to_string(),
                    refresh_token: None,
                    chain: None,
                    account: None,
                    handle: None,
                    display_name: None,
                    authority: authority_body(&state),
                })
                .into_response(),
            )
        }
        Ok(Consume::Mismatch) => refusal(
            StatusCode::FORBIDDEN,
            "mismatch",
            "this launch belongs to another account",
        ),
        Ok(Consume::Expired) => {
            refusal(StatusCode::GONE, "expired", "this launch code has expired")
        }
        Ok(Consume::Unknown) => refusal(
            StatusCode::GONE,
            "unknown",
            "this launch code was never issued or is already spent",
        ),
        Err(error) => {
            tracing::error!(error = %error, "launch code could not be consumed");
            AppError::Unavailable.into_response()
        }
    }
}

/// One account may hold [`play::MAX_LIVE_TICKETS`] unspent codes. Answering 429 rather than minting a fourth is the
/// difference between a script and an outage, and it is per account rather than per address because a hundred
/// players behind one school NAT are a hundred accounts.
pub(crate) async fn admit_launch(
    state: &AppState,
    account: &crate::ids::Pseudonym,
) -> Option<Response> {
    match play::admit_new_launch(state.launch_codes.as_ref(), account, state.now()).await {
        Ok(true) => None,
        Ok(false) => {
            if let Some(metrics) = &state.metrics {
                metrics.rate_limited();
            }
            tracing::warn!("launch quota refused a fourth live ticket");
            Some(
                AppError::TooManyRequests {
                    retry_after_secs: u64::try_from(play::TICKET_TTL_SECS).unwrap_or(60),
                }
                .into_response(),
            )
        }
        Err(error) => {
            tracing::error!(error = %error, "live launch codes could not be counted");
            Some(AppError::Unavailable.into_response())
        }
    }
}

/// Redeem a code for a launcher that has no chain yet, and hand it one.
///
/// This is the whole of "pressing Play is the sign-in". The code was minted behind a signed-in session, belongs to one
/// account, is bound to this origin, works once and lives a minute; the launcher holding it proved everything the
/// device-approval page would have asked it to prove with a second code. Binding is therefore a signature on a fact the
/// account already stated, not a new permission: the chain it starts is the same chain a browser approval produces, it
/// can be revoked from settings like any other, and it dies on the same ninety-day cap.
///
/// The refusal words match the chain path on purpose, so a launcher has one vocabulary for one exchange.
///
/// This path is deliberately outside [`ExchangeQuota`]: the account is not known until the code is spent, and
/// refusing afterwards would burn a launch that already succeeded. It does not need the bucket — a bind needs a
/// code, a code comes from a mint, and the mint path caps an account at [`play::MAX_LIVE_TICKETS`] live ones.
async fn bind_and_exchange(state: &AppState, code: &LaunchCode, now: i64) -> Response {
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        return AppError::Unavailable.into_response();
    };
    let intent = match state.launch_codes.take(code, &origin, now).await {
        Ok(play::Take::Taken(intent)) => intent,
        Ok(play::Take::Mismatch) => {
            return refusal(
                StatusCode::FORBIDDEN,
                "mismatch",
                "this launch was minted by another site",
            );
        }
        Ok(play::Take::Expired) => {
            return refusal(StatusCode::GONE, "expired", "this launch code has expired");
        }
        Ok(play::Take::Unknown) => {
            return refusal(
                StatusCode::GONE,
                "unknown",
                "this launch code was never issued or is already spent",
            );
        }
        Err(error) => {
            tracing::error!(error = %error, "launch code could not be taken for a binding");
            return AppError::Unavailable.into_response();
        }
    };
    if let Err(error) =
        state
            .launch_attempts
            .report_by_code(code, play::LaunchStatus::Redeemed, now)
    {
        tracing::warn!(error = %error, "a bound launch could not be marked on its attempt");
    }
    let (refresh, chain) = match state.device_flow.bind(&intent.account, now).await {
        Ok(bound) => bound,
        Err(error) => {
            tracing::error!(error = %error, "a device could not be bound by a launch code");
            return AppError::Unavailable.into_response();
        }
    };
    let (handle, display_name) = match crate::routes::device::account_labels(state, &intent.account)
        .await
    {
        Ok(labels) => labels,
        Err(error) => {
            // The chain exists and the code is spent; refusing here would strand a launch that already succeeded over a
            // missing display name. The launcher shows what it has and learns the rest on its next refresh.
            tracing::warn!(error = %error, "account labels could not be read for a bound device");
            (None, None)
        }
    };
    no_store(
        Json(ExchangeResponse {
            game: intent.game.into_inner().to_string(),
            jti: intent.jti.to_string(),
            refresh_token: Some(refresh.expose().to_owned()),
            chain: Some(chain.to_string()),
            account: Some(intent.account.as_str().to_owned()),
            handle,
            display_name,
            authority: authority_body(state),
        })
        .into_response(),
    )
}

/// What the page receives when it asks about a launch.
#[derive(Debug, Serialize)]
pub struct PlayStatusResponse {
    /// One of `created`, `redeemed`, `launching`, `started`, `refused`, `needs-sign-in`, `expired`,
    /// `unknown`.
    pub status: &'static str,
}

/// The page's question: which launch.
#[derive(Debug, Deserialize)]
pub struct PlayStatusQuery {
    /// The attempt id minted with the code.
    pub attempt: String,
}

/// What a launcher reports: the code it holds, its chain, and how far it got.
#[derive(Debug, Deserialize)]
pub struct PlayReportRequest {
    /// The 43-character code from the link.
    pub code: String,
    /// The launcher's device refresh token.
    pub refresh_token: String,
    /// `launching`, `started`, `refused` or `needs-sign-in`.
    pub status: String,
}

/// Read what became of a launch. No session: the attempt id is the whole capability, it is unguessable, it
/// expires, and it grants nothing but this sentence.
pub async fn status_read_endpoint(
    State(state): State<AppState>,
    Query(query): Query<PlayStatusQuery>,
) -> Response {
    if query.attempt.len() < 16 || query.attempt.len() > 64 {
        return AppError::BadRequest.into_response();
    }
    match state
        .launch_attempts
        .read(query.attempt.trim(), state.now())
    {
        Ok(status) => no_store(
            Json(PlayStatusResponse {
                status: status.as_str(),
            })
            .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "launch attempt could not be read");
            AppError::Unavailable.into_response()
        }
    }
}

/// A launcher saying how far it got, authenticated by the same device chain the exchange uses. Only the
/// transitions a launcher can actually observe are accepted: `created`, `redeemed` and `expired` belong to the
/// origin, and a client that could report them could make a page claim a launch that never happened.
pub async fn status_report_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<PlayReportRequest>,
) -> Response {
    let Ok(code) = LaunchCode::parse(body.code.trim()) else {
        return AppError::BadRequest.into_response();
    };
    let Some(status) = play::LaunchStatus::parse(body.status.trim()) else {
        return AppError::BadRequest.into_response();
    };
    if !matches!(
        status,
        play::LaunchStatus::Launching
            | play::LaunchStatus::Started
            | play::LaunchStatus::Refused
            | play::LaunchStatus::NeedsSignIn
    ) {
        return AppError::BadRequest.into_response();
    }
    let now = state.now();
    // `needs-sign-in` is the one report a machine without a chain must still be able to make, because that is
    // the machine it is about. The code is the capability for it: single-use, sixty seconds, bound to one origin
    // and one account, and the state it sets says nothing about the account it belongs to.
    if status != play::LaunchStatus::NeedsSignIn {
        match state
            .device_flow
            .account_for_token(body.refresh_token.trim(), now)
            .await
        {
            Ok(Some(_)) => {}
            Ok(None) => return no_store(StatusCode::UNAUTHORIZED.into_response()),
            Err(error) => {
                tracing::error!(error = %error, "launcher chain could not be read for a launch report");
                return AppError::Unavailable.into_response();
            }
        }
    }
    match state.launch_attempts.report_by_code(&code, status, now) {
        Ok(current) => no_store(
            Json(PlayStatusResponse {
                status: current.as_str(),
            })
            .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "a launch report could not be recorded");
            AppError::Unavailable.into_response()
        }
    }
}

fn refusal(status: StatusCode, word: &'static str, reason: &'static str) -> Response {
    no_store(
        (
            status,
            Json(RefusalBody {
                status: word,
                reason,
            }),
        )
            .into_response(),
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
    fn f08_the_response_names_the_code_the_link_and_the_window() {
        let response = PlayResponse {
            code: "a".repeat(43),
            deep_link: format!("decay://join?code={}", "a".repeat(43)),
            expires_in: play::TICKET_TTL_SECS,
            attempt: "b".repeat(43),
        };
        let json = serde_json::to_value(&response).expect("json");
        assert_eq!(json["expires_in"], play::TICKET_TTL_SECS);
        assert!(
            json["deep_link"]
                .as_str()
                .expect("link")
                .starts_with("decay://join?code=")
        );
        assert_eq!(json["code"].as_str().expect("code").len(), 43);
        // The attempt rides beside the code and never inside the link: a URL that carried it would put a second
        // identity in something people paste into chat.
        assert_eq!(json["attempt"].as_str().expect("attempt").len(), 43);
        assert!(
            !json["deep_link"]
                .as_str()
                .expect("link")
                .contains(json["attempt"].as_str().expect("attempt"))
        );
    }

    #[test]
    fn f08_the_exchange_names_an_authority_only_when_the_deployment_does() {
        // The body the launcher reads: `kind` is a word it can refuse, `url` is the join file's spelling, and the
        // field is absent rather than empty when the site places through nothing - an empty string would be an
        // address the launcher would try to parse.
        let named = serde_json::to_value(AuthorityBody {
            kind: "gateway",
            url: "203.0.113.7:40841".to_owned(),
        })
        .expect("json");
        assert_eq!(named["kind"], "gateway");
        assert_eq!(named["url"], "203.0.113.7:40841");

        let none: Option<AuthorityBody> = None;
        let body = ExchangeResponse {
            game: "00000000-0000-0000-0000-000000000000".to_owned(),
            jti: "j".to_owned(),
            refresh_token: None,
            chain: None,
            account: None,
            handle: None,
            display_name: None,
            authority: none,
        };
        let json = serde_json::to_value(&body).expect("json");
        assert!(
            json.get("authority").is_none(),
            "an unnamed authority was serialized"
        );
    }

    #[test]
    fn f08_a_body_that_is_not_an_game_id_is_not_guessed_at() {
        assert!(Uuid::parse_str("moon").is_err());
        assert!(Uuid::parse_str("").is_err());
        assert!(Uuid::parse_str("00000000-0000-0000-0000-000000000000").is_ok());
    }

    #[test]
    fn f08_every_refusal_names_itself() {
        let mismatch = serde_json::to_value(RefusalBody {
            status: "mismatch",
            reason: "this launch belongs to another account",
        })
        .expect("json");
        assert_eq!(mismatch["status"], "mismatch");
        assert!(
            mismatch["reason"]
                .as_str()
                .expect("reason")
                .contains("another account")
        );
    }
}
