//! The editor's device flow (A2, `ACCOUNTS` §3).
//!
//! `POST /v1/editor/device` starts an authorization, `POST /v1/editor/device/token` collects it, and `/auth/device`
//! is the signed-in browser page that approves one by typing its eight characters. The page shows the claiming
//! device's name, platform and age before asking "is this you?" — an approval screen that shows only a code teaches
//! people to approve anything.
//!
//! Approval needs a live session, a CSRF token bound to that session, and a session no older than fifteen minutes.
//! Every answer is `no-store`, because a device code in a cache is a login somebody else can finish.
//!
//! @requirements F-04, F-05, F-10

use axum::Json;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::auth::Approval;
use crate::auth::device::{DeviceCode, DeviceRequest, Poll, Refresh, UserCode};
use crate::auth::placement_token;
use crate::auth::session::{AuthLevel, Session, SessionToken, token_from_cookie_header};
use crate::data::accounts::Accounts;
use crate::error::AppError;
use crate::http::ApiJson;
use crate::i18n::Locale;
use crate::templates::{DevicePage, DeviceView, device_page};

/// How old a session may be and still approve an editor: a fresh sign-in is the point of the screen (`ACCOUNTS` §3).
pub const APPROVAL_SESSION_MAX_AGE_SECS: i64 = 15 * 60;

/// What the editor posts to start.
#[derive(Debug, Deserialize)]
pub struct StartRequest {
    /// A short name for the machine.
    pub name: String,
    /// `windows`, `linux` or `macos`.
    pub platform: String,
}

/// What the editor receives. The verification URI is shown beside the code so the person knows where to type it.
#[derive(Debug, Serialize)]
pub struct StartResponse {
    /// Secret half; the editor keeps it and never shows it.
    pub device_code: String,
    /// Shown to the person, `ABCD-EFGH`.
    pub user_code: String,
    /// Where to approve, absolute.
    pub verification_uri: String,
    /// Seconds until the code expires.
    pub expires_in: i64,
    /// Seconds to wait between polls.
    pub interval: i64,
}

/// What the editor posts to collect.
#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    /// The secret half from [`StartResponse`].
    pub device_code: String,
}

/// What the editor posts to rotate its chain.
#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
    /// The token the editor holds now.
    pub refresh_token: String,
}

/// What the editor posts when the person signs out on that device.
#[derive(Debug, Deserialize)]
pub struct RevokeRequest {
    /// The chain token the editor is giving up.
    pub refresh_token: String,
}

/// The live account behind a chain, without spending a rotation.
#[derive(Debug, Serialize)]
pub struct StatusResponse {
    /// The account's public pseudonym. Used only for the derived mark, never shown as a name.
    pub account: String,
    /// The creator handle, when the account has one.
    pub handle: Option<String>,
    /// The profile display name, when the account has one and no handle exists.
    pub display_name: Option<String>,
    /// Seconds until the chain needs a new approval.
    pub chain_expires_in: i64,
}

/// The successor token, or a refusal the editor can tell from a network error.
#[derive(Debug, Serialize)]
pub struct RefreshResponse {
    /// The token to use next; the presented one is spent.
    pub refresh_token: String,
    /// The account's public pseudonym. Used only for the derived mark, never shown as a name.
    pub account: String,
    /// The creator handle, when the account has one.
    pub handle: Option<String>,
    /// The profile display name, when the account has one and no handle exists.
    pub display_name: Option<String>,
    /// Seconds until the chain needs a new approval.
    pub chain_expires_in: i64,
}

/// What the token endpoint answers on success.
#[derive(Debug, Serialize)]
pub struct TokenResponse {
    /// The refresh chain's first token.
    pub refresh_token: String,
    /// The chain id, so sign-out can revoke this device alone.
    pub chain: String,
    /// The account's public pseudonym. Kept for the editor's derived mark, never shown as a name.
    pub account: String,
    /// The creator handle, so the editor can say "Signed in as @name".
    pub handle: Option<String>,
    /// The profile display name, when the account has one and no handle exists.
    pub display_name: Option<String>,
    /// Seconds until the chain must be approved again.
    pub chain_expires_in: i64,
}

/// A non-success answer: one stable status word and nothing else.
#[derive(Debug, Serialize)]
pub struct StatusBody {
    /// `pending`, `slow_down`, `expired` or `unknown`.
    pub status: &'static str,
}

/// Optional code from the link the editor showed.
#[derive(Debug, Deserialize)]
pub struct ApprovalQuery {
    /// `ABCD-EFGH`, if the person followed a link that carried it.
    pub user_code: Option<String>,
}

/// What the approval form posts.
#[derive(Debug, Deserialize)]
pub struct ApprovalForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The eight-character code.
    pub user_code: String,
}

/// Start a device authorization.
pub async fn start_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<StartRequest>,
) -> Response {
    let Ok(request) = DeviceRequest::parse(&body.name, &body.platform) else {
        return AppError::BadRequest.into_response();
    };
    match state.device_flow.start(request, state.now()).await {
        Ok(started) => {
            let base = state.settings.server.base_url.trim_end_matches('/');
            let body = Json(StartResponse {
                device_code: started.device_code.expose().to_owned(),
                user_code: started.user_code.display(),
                verification_uri: format!("{base}/auth/device"),
                expires_in: crate::auth::device::DEVICE_CODE_TTL_SECS,
                interval: crate::auth::device::POLL_INTERVAL_SECS,
            });
            no_store(body.into_response())
        }
        Err(error) => {
            tracing::error!(error = %error, "device code could not be issued");
            AppError::Unavailable.into_response()
        }
    }
}

/// Collect an authorized device code. Approved exactly once; pending is 202; a too-early poll is 429 with a retry hint.
pub async fn token_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<TokenRequest>,
) -> Response {
    let Ok(code) = DeviceCode::parse(body.device_code.trim()) else {
        return AppError::BadRequest.into_response();
    };
    match state.device_flow.poll(&code, state.now()).await {
        Ok(Poll::Approved {
            account,
            refresh,
            chain,
        }) => {
            let (handle, display_name) = match account_labels(&state, &account).await {
                Ok(labels) => labels,
                Err(error) => {
                    // The device code is already spent here, so refusing the login would strand a valid chain. The
                    // editor can show a neutral label and recover the account's handle on its next refresh.
                    tracing::warn!(error = %error, "account labels could not be read for a new editor");
                    (None, None)
                }
            };
            let body = Json(TokenResponse {
                refresh_token: refresh.expose().to_owned(),
                chain: chain.to_string(),
                account: account.as_str().to_owned(),
                handle,
                display_name,
                chain_expires_in: crate::auth::device::CHAIN_TTL_SECS,
            });
            no_store(body.into_response())
        }
        Ok(Poll::Pending) => {
            no_store((StatusCode::ACCEPTED, Json(StatusBody { status: "pending" })).into_response())
        }
        Ok(Poll::SlowDown) => {
            let mut response = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(StatusBody {
                    status: "slow_down",
                }),
            )
                .into_response();
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
            no_store(response)
        }
        Ok(Poll::Expired) => {
            no_store((StatusCode::GONE, Json(StatusBody { status: "expired" })).into_response())
        }
        Ok(Poll::Unknown) => {
            no_store((StatusCode::GONE, Json(StatusBody { status: "unknown" })).into_response())
        }
        Err(error) => {
            tracing::error!(error = %error, "device poll failed");
            AppError::Unavailable.into_response()
        }
    }
}

pub(crate) async fn account_labels(
    state: &AppState,
    account: &crate::ids::Pseudonym,
) -> crate::error::Result<(Option<String>, Option<String>)> {
    let Some(db) = state.db.as_ref() else {
        return Ok((None, None));
    };
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(account.as_str())
        .await?
    {
        Some(account) => Ok((account.handle, account.display_name)),
        None => Ok((None, None)),
    }
}

/// Rotate a refresh chain (D11).
///
/// The chain is the editor's only credential, and this is the only place it is presented again. A revoked or reused
/// chain answers 401 here, which is how "sign out everywhere", a password change and erasure reach an editor that was
/// already running when they happened.
pub async fn refresh_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<RefreshRequest>,
) -> Response {
    let now = state.now();
    // The chain names the account. Reading it before rotating is what lets the editor refresh the label it shows as
    // well as the credential: a handle change or a profile edit reaches an editor that was already running.
    let account = match state
        .device_flow
        .account_for_token(body.refresh_token.trim(), now)
        .await
    {
        Ok(Some(account)) => account,
        Ok(None) => {
            // `account_for_token` accepts the current token and the previous one inside the grace window. A spent token
            // older than that is still a reuse signal, and `refresh` is the authority that revokes the whole chain for
            // it. Returning "expired" without calling `refresh` would leave that chain live.
            return refused_refresh(&state, body.refresh_token.trim(), now).await;
        }
        Err(error) => {
            // A store outage is not an expired credential. Letting the editor treat it as one would erase a valid
            // session on the client. The same distinction is why the refresh itself answers 503 below.
            tracing::error!(error = %error, "device chain could not be read for refresh");
            return AppError::Unavailable.into_response();
        }
    };
    let (handle, display_name) = match account_labels(&state, &account).await {
        Ok(labels) => labels,
        Err(error) => {
            // The chain is still valid; the labels are not. Refusing here leaves the credential unspent and keeps the
            // editor's saved handle in place, which is better than teaching it that the account has no name.
            tracing::error!(error = %error, "account labels could not be read for refresh");
            return AppError::Unavailable.into_response();
        }
    };
    // Read the remaining life before rotating: after a successful refresh the old token is spent, and a failed query
    // must not leave the client holding a successor it never received.
    let chain_expires_in = match state
        .device_flow
        .chain_expires_in(body.refresh_token.trim(), now)
        .await
    {
        Ok(Some(seconds)) => seconds,
        Ok(None) => {
            return no_store(
                (
                    StatusCode::UNAUTHORIZED,
                    Json(StatusBody { status: "expired" }),
                )
                    .into_response(),
            );
        }
        Err(error) => {
            tracing::error!(error = %error, "device chain lifetime could not be read for refresh");
            return AppError::Unavailable.into_response();
        }
    };
    match state
        .device_flow
        .refresh(body.refresh_token.trim(), now)
        .await
    {
        Ok(Refresh::Rotated(token) | Refresh::Idempotent(token)) => {
            let body = Json(RefreshResponse {
                refresh_token: token.expose().to_owned(),
                account: account.as_str().to_owned(),
                handle,
                display_name,
                chain_expires_in,
            });
            no_store(body.into_response())
        }
        Ok(Refresh::Reuse) => no_store(
            (
                StatusCode::UNAUTHORIZED,
                Json(StatusBody { status: "reuse" }),
            )
                .into_response(),
        ),
        Ok(Refresh::Expired) => no_store(
            (
                StatusCode::UNAUTHORIZED,
                Json(StatusBody { status: "expired" }),
            )
                .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "refresh chain could not be rotated");
            AppError::Unavailable.into_response()
        }
    }
}

/// Rotate a token whose account lookup was refused. Reuse and expiry are the two answers that revoke the chain;
/// anything else is a store contradiction or an outage, and neither is an expired credential.
async fn refused_refresh(state: &AppState, token: &str, now: i64) -> Response {
    match state.device_flow.refresh(token, now).await {
        Ok(Refresh::Reuse) => no_store(
            (
                StatusCode::UNAUTHORIZED,
                Json(StatusBody { status: "reuse" }),
            )
                .into_response(),
        ),
        Ok(Refresh::Expired) => no_store(
            (
                StatusCode::UNAUTHORIZED,
                Json(StatusBody { status: "expired" }),
            )
                .into_response(),
        ),
        Ok(Refresh::Rotated(_) | Refresh::Idempotent(_)) => {
            tracing::error!("refresh accepted a token the account lookup refused");
            AppError::Unavailable.into_response()
        }
        Err(error) => {
            tracing::error!(error = %error, "device chain could not be rotated after lookup refusal");
            AppError::Unavailable.into_response()
        }
    }
}

/// Read whether a chain is still live, and return its current labels, without rotating it. A running editor or player
/// polls this so "sign out everywhere" and a password change reach it within the poll interval. Rotating here would
/// make two clients sharing this Windows credential fight over the one counter, so this endpoint only reads.
pub async fn status_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<RefreshRequest>,
) -> Response {
    let now = state.now();
    let token = body.refresh_token.trim();
    let account = match state.device_flow.account_for_token(token, now).await {
        Ok(Some(account)) => account,
        Ok(None) => {
            return no_store(
                (
                    StatusCode::UNAUTHORIZED,
                    Json(StatusBody { status: "expired" }),
                )
                    .into_response(),
            );
        }
        Err(error) => {
            tracing::error!(error = %error, "device chain could not be read for status");
            return AppError::Unavailable.into_response();
        }
    };
    let (handle, display_name) = match account_labels(&state, &account).await {
        Ok(labels) => labels,
        Err(error) => {
            tracing::error!(error = %error, "account labels could not be read for status");
            return AppError::Unavailable.into_response();
        }
    };
    let chain_expires_in = match state.device_flow.chain_expires_in(token, now).await {
        Ok(Some(seconds)) => seconds,
        Ok(None) => {
            return no_store(
                (
                    StatusCode::UNAUTHORIZED,
                    Json(StatusBody { status: "expired" }),
                )
                    .into_response(),
            );
        }
        Err(error) => {
            tracing::error!(error = %error, "device chain lifetime could not be read for status");
            return AppError::Unavailable.into_response();
        }
    };
    no_store(
        Json(StatusResponse {
            account: account.as_str().to_owned(),
            handle,
            display_name,
            chain_expires_in,
        })
        .into_response(),
    )
}

/// What the editor posts to bind this device's key to its account.
#[derive(Debug, Deserialize)]
pub struct PlacementTokenRequest {
    /// The editor's live device chain. Minting spends nothing, so one chain covers every play until the key changes.
    pub refresh_token: String,
    /// The device's own Ed25519 public key, 64 hex characters. The game derived it at first launch and keeps the seed.
    pub client_pubkey: String,
}

/// What the editor receives. The token is the shard's 128 bytes as 256 hex characters.
#[derive(Debug, Serialize)]
pub struct PlacementTokenResponse {
    /// The bytes the handshake carries.
    pub token: String,
    /// Which issuer key signed them. A shard logs the id it resolved, so a mismatch is a number rather than a mystery.
    pub issuer_kid: u32,
    /// Seconds until the shard refuses it. The device answers the handshake with its own key, so this is not a session.
    pub expires_in: i64,
}

/// Mint the token a shard handshake carries (`R-DELEGATED-KEYS`).
///
/// The origin is the only holder of the issuer key, and this is the only route that uses it. What is minted says "this
/// device is this account"; it names no game, and placement is what decides where the account may play. The
/// shard verifies the signature and then challenges the device for the private half of `client_pubkey`, which is why a
/// token copied off the wire is not a login.
pub async fn placement_token_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<PlacementTokenRequest>,
) -> Response {
    let issuer = match placement_token::shared_issuer() {
        Ok(Some(issuer)) => issuer,
        Ok(None) => {
            // Not a fault and not a retry: this deployment does not issue signed handshakes, and a launcher that keeps
            // asking will keep being told the same thing.
            return no_store(
                (
                    StatusCode::NOT_IMPLEMENTED,
                    Json(StatusBody {
                        status: "unconfigured",
                    }),
                )
                    .into_response(),
            );
        }
        Err(error) => {
            tracing::error!(error = %error, "the placement issuer seed is not a 32-byte hex value");
            return no_store(
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(StatusBody {
                        status: "misconfigured",
                    }),
                )
                    .into_response(),
            );
        }
    };
    // Before the store: a key that is not 64 hex characters is the editor's mistake, and answering it costs a parse
    // rather than a query.
    let Some(client_pubkey) = placement_token::pubkey_from_hex(&body.client_pubkey) else {
        return no_store(
            (
                StatusCode::BAD_REQUEST,
                Json(StatusBody {
                    status: "bad_pubkey",
                }),
            )
                .into_response(),
        );
    };
    let now = state.now();
    let account = match state
        .device_flow
        .account_for_token(body.refresh_token.trim(), now)
        .await
    {
        Ok(Some(account)) => account,
        Ok(None) => {
            return no_store(
                (
                    StatusCode::UNAUTHORIZED,
                    Json(StatusBody { status: "expired" }),
                )
                    .into_response(),
            );
        }
        Err(error) => {
            tracing::error!(error = %error, "device chain could not be read for a placement token");
            return AppError::Unavailable.into_response();
        }
    };
    let minted = issuer.mint(
        placement_token::user_id_for(account.as_str()),
        &client_pubkey,
        now,
    );
    no_store(
        Json(PlacementTokenResponse {
            token: placement_token::token_hex(&minted),
            issuer_kid: issuer.kid(),
            expires_in: placement_token::LIFETIME_SECS,
        })
        .into_response(),
    )
}

/// Revoke the chain this editor holds. This is the server half of "Sign out" in the editor; the local credential is
/// already gone by the time it arrives, so a refusal is only a Security-list inconsistency, never a live local session.
pub async fn revoke_endpoint(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<RevokeRequest>,
) -> Response {
    match state
        .device_flow
        .revoke_token(body.refresh_token.trim(), state.now())
        .await
    {
        Ok(true) => no_store(StatusCode::NO_CONTENT.into_response()),
        Ok(false) => no_store(
            (
                StatusCode::UNAUTHORIZED,
                Json(StatusBody { status: "expired" }),
            )
                .into_response(),
        ),
        Err(error) => {
            tracing::error!(error = %error, "editor could not be revoked");
            AppError::Unavailable.into_response()
        }
    }
}

/// The approval page. A signed-in browser gets a form; without a session it gets a sign-in link.
pub async fn approval_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ApprovalQuery>,
) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            // A signed-out visitor is sent to sign in and brought straight back, rather than told to "sign in" and left
            // with no way to keep the code the editor is showing. This is the editor's whole sign-in path: the browser is
            // the account, and the editor only ever holds a code.
            return signin_redirect(query.user_code.as_deref().unwrap_or_default());
        }
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for device approval");
            return AppError::Unavailable.into_response();
        }
    };
    if !fresh_enough(&session, now) {
        return signin_redirect(query.user_code.as_deref().unwrap_or_default());
    }

    let typed = query.user_code.as_deref().unwrap_or_default();
    let parsed = UserCode::parse(typed).ok();
    let code = parsed
        .as_ref()
        .map_or_else(|| typed.to_owned(), UserCode::display);
    let view = match parsed.as_ref() {
        Some(code) => match state.device_flow.describe(code, now).await {
            Ok(view) => view,
            Err(error) => {
                tracing::error!(error = %error, "device request could not be read for approval");
                return AppError::Unavailable.into_response();
            }
        },
        None => None,
    };
    let focused = view.as_ref().map(|request| DeviceView {
        name: &request.name,
        platform: request.platform.as_str(),
        age_secs: now.saturating_sub(request.requested_at),
    });
    let Ok(csrf) = state.csrf.issue(token.hash().as_bytes(), now) else {
        return AppError::Unavailable.into_response();
    };
    let markup = device_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        DevicePage {
            done: false,
            csrf: Some(&csrf),
            view: focused,
            message: None,
            code: &code,
        },
    );
    let mut response = page(locale, markup, StatusCode::OK);
    if let Ok(cookie) = state.csrf.cookie(&csrf) {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    response
}

/// Approve one waiting code. The form is session-bound, CSRF-checked, and refused when the session is stale.
pub async fn approve_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<ApprovalForm>,
) -> Response {
    let locale = locale(&state, &headers);
    let now = state.now();
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return signin_redirect(&form.user_code),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for device approval");
            return AppError::Unavailable.into_response();
        }
    };
    if !fresh_enough(&session, now) {
        return signin_redirect(&form.user_code);
    }
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), now)
    {
        return message_page(&state, locale, "device.forged", "", StatusCode::FORBIDDEN);
    }
    let Ok(code) = UserCode::parse(&form.user_code) else {
        return message_page(
            &state,
            locale,
            "device.unknown",
            &form.user_code,
            StatusCode::BAD_REQUEST,
        );
    };
    match state
        .device_flow
        .approve(&code, &session.subject, now)
        .await
    {
        Ok(Approval::Approved) => {
            let message = state.i18n.t(locale, "device.approved");
            let markup = device_page(
                locale,
                &state.i18n,
                &state.asset_urls,
                DevicePage {
                    done: true,
                    csrf: None,
                    view: None,
                    message: Some(&message),
                    code: "",
                },
            );
            page(locale, markup, StatusCode::OK)
        }
        Ok(_) => message_page(
            &state,
            locale,
            "device.unknown",
            &code.display(),
            StatusCode::BAD_REQUEST,
        ),
        Err(error) => {
            tracing::error!(error = %error, "device approval failed");
            AppError::Unavailable.into_response()
        }
    }
}

/// Send the browser to sign in, and back to this page with its code afterwards. `safe_next` and the login page's own
/// encoding carry the path through Discord and back.
fn signin_redirect(code: &str) -> Response {
    let code = code.trim();
    let next = if code.is_empty() {
        "/auth/device".to_owned()
    } else {
        format!("/auth/device?user_code={code}")
    };
    let mut target = String::from("/login?next=");
    for byte in next.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            target.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut target, "%{byte:02X}");
        }
    }
    let mut response = (StatusCode::SEE_OTHER, Html(String::new())).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&target) {
        headers.insert(header::LOCATION, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}

/// A page carrying one localized message and no form.
fn message_page(
    state: &AppState,
    locale: Locale,
    key: &str,
    code: &str,
    status: StatusCode,
) -> Response {
    let message = state.i18n.t(locale, key);
    let markup = device_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        DevicePage {
            done: false,
            csrf: None,
            view: None,
            message: Some(&message),
            code,
        },
    );
    page(locale, markup, status)
}

pub(crate) fn fresh_enough(session: &Session, now: i64) -> bool {
    session.auth_level == AuthLevel::Staff
        || now.saturating_sub(session.issued_at) <= APPROVAL_SESSION_MAX_AGE_SECS
}

/// Resolve a browser session while preserving a store outage. API callers must use this rather than
/// [`current_session`]: an expired cookie is `401`, but a database that cannot answer is `503`, and clients must not
/// discard a valid credential because the server had a bad minute.
pub(crate) async fn current_session_checked(
    state: &AppState,
    headers: &HeaderMap,
) -> crate::error::Result<Option<(SessionToken, Session)>> {
    let Some(raw) = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
    else {
        return Ok(None);
    };
    let Some(token) = token_from_cookie_header(raw) else {
        return Ok(None);
    };
    let Some(session) = state.sessions.get(&token).await? else {
        return Ok(None);
    };
    Ok(session.is_valid_at(state.now()).then_some((token, session)))
}

pub(crate) fn locale(state: &AppState, headers: &HeaderMap) -> Locale {
    state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    )
}

fn page(locale: Locale, body: maud::Markup, status: StatusCode) -> Response {
    let mut response = (status, Html(body.into_string())).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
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
    fn f10_the_start_answer_names_the_code_the_page_and_the_waits() {
        let body = StartResponse {
            device_code: "a".repeat(43),
            user_code: "ABCD-EFGH".to_owned(),
            verification_uri: "https://d8.ie/auth/device".to_owned(),
            expires_in: crate::auth::device::DEVICE_CODE_TTL_SECS,
            interval: crate::auth::device::POLL_INTERVAL_SECS,
        };
        let json = serde_json::to_value(&body).expect("json");
        assert_eq!(json["expires_in"], 600);
        assert_eq!(json["interval"], 5);
        assert!(
            json["verification_uri"]
                .as_str()
                .expect("uri")
                .starts_with("https://")
        );
        assert_eq!(json["user_code"].as_str().expect("code").len(), 9);
    }

    #[test]
    fn f10_approval_needs_a_fresh_session() {
        let session = |issued_at, level| Session {
            subject: crate::ids::Pseudonym::parse("acct_000000000000000000000000").expect("who"),
            auth_level: level,
            amr: vec![crate::auth::session::AuthMethod::Password],
            issued_at,
            expires_at: issued_at + 3_600,
            revoked_at: None,
        };
        assert!(fresh_enough(
            &session(1_000, AuthLevel::Authenticated),
            1_900
        ));
        assert!(!fresh_enough(
            &session(1_000, AuthLevel::Authenticated),
            1_901
        ));
        assert!(fresh_enough(&session(1_000, AuthLevel::Staff), 9_000));
    }

    #[test]
    fn f10_signing_in_keeps_the_code_the_editor_is_waiting_on() {
        let response = signin_redirect("ABCD-EFGH");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers().get(header::LOCATION).expect("location"),
            "/login?next=%2Fauth%2Fdevice%3Fuser_code%3DABCD-EFGH"
        );
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            signin_redirect("").headers().get(header::LOCATION).unwrap(),
            "/login?next=%2Fauth%2Fdevice"
        );
    }

    #[test]
    fn f10_a_device_code_that_is_not_one_is_refused_before_storage() {
        assert!(DeviceCode::parse("short").is_err());
        assert!(DeviceCode::parse(&"a".repeat(43)).is_ok());
    }
}
