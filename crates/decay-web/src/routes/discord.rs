//! Discord sign-in.
//!
//! Two routes and one rule: an account created here has no password, so losing the provider means losing that account
//! until an operator helps. Recovery codes stay the way back in - this is the only door, not the only way home.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::discord::{DISCORD_PROVIDER, OAUTH_COOKIE, Pending, clear_cookie};
use crate::auth::session::{AuthLevel, AuthMethod, session_cookie, viewer_hint_cookie};
use crate::data::accounts::Accounts;
use crate::error::AppError;
use crate::ids::Pseudonym;
use crate::routes::accounts::mint_pseudonym;
use crate::templates::notice_page;

/// What Discord sends back.
#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    /// The authorization code.
    #[serde(default)]
    pub code: Option<String>,
    /// The state we sent.
    #[serde(default)]
    pub state: Option<String>,
    /// A refusal from the provider.
    #[serde(default)]
    pub error: Option<String>,
}

/// Where to come back to, from the sign-in page or the editor's approval link.
#[derive(Debug, Deserialize)]
pub struct NextQuery {
    /// A same-site path, validated by [`crate::auth::discord::safe_next`].
    #[serde(default)]
    pub next: Option<String>,
}

/// Start a sign-in: mint the pending pair, set it, and send the browser to Discord.
pub async fn start_endpoint(
    State(state): State<AppState>,
    Query(query): Query<NextQuery>,
) -> Response {
    let Some(discord) = state.discord.as_ref() else {
        return notice(
            &state,
            "auth.discord.unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
        );
    };
    let mut pending = match discord.pending() {
        Ok(pending) => pending,
        Err(error) => {
            tracing::error!(error = %error, "oauth pending could not be minted");
            return AppError::Internal.into_response();
        }
    };
    pending.next = query
        .next
        .as_deref()
        .and_then(crate::auth::discord::safe_next);
    let cookie = match pending.cookie(discord.key()) {
        Ok(cookie) => cookie,
        Err(error) => {
            tracing::error!(error = %error, "oauth cookie could not be built");
            return AppError::Internal.into_response();
        }
    };
    let url = match discord.authorize_url(&pending) {
        Ok(url) => url,
        Err(error) => {
            tracing::error!(error = %error, "authorize url could not be built");
            return AppError::Internal.into_response();
        }
    };
    let mut response = Redirect::to(&url).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Finish a sign-in: check the state, exchange the code, then find or create the account.
#[allow(clippy::too_many_lines)]
pub async fn callback_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Response {
    let Some(discord) = state.discord.as_ref() else {
        return notice(
            &state,
            "auth.discord.unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
        );
    };
    if query.error.is_some() {
        return notice(&state, "auth.discord.failed", StatusCode::FORBIDDEN);
    }
    let Some(db) = state.db.as_ref() else {
        return notice(
            &state,
            "auth.discord.no_database",
            StatusCode::SERVICE_UNAVAILABLE,
        );
    };
    let Some(pending) = pending_from(&headers, discord.key()) else {
        return notice(&state, "auth.discord.state", StatusCode::BAD_REQUEST);
    };
    let (Some(code), Some(returned)) = (query.code.as_deref(), query.state.as_deref()) else {
        return notice(&state, "auth.discord.state", StatusCode::BAD_REQUEST);
    };
    if !crate::crypto::constant_eq_str(&pending.state, returned) {
        return notice(&state, "auth.discord.state", StatusCode::BAD_REQUEST);
    }

    let access = match discord.exchange(code, &pending.verifier).await {
        Ok(access) => access,
        Err(error) => {
            tracing::warn!(error = %error, "discord code exchange failed");
            return notice(&state, "auth.discord.failed", StatusCode::BAD_GATEWAY);
        }
    };
    let subject = match discord.subject(&access).await {
        Ok(subject) => subject,
        Err(error) => {
            tracing::warn!(error = %error, "discord subject lookup failed");
            return notice(&state, "auth.discord.failed", StatusCode::BAD_GATEWAY);
        }
    };

    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_identity(DISCORD_PROVIDER, &subject).await {
        Ok(Some(account)) => account,
        Ok(None) => {
            let pseudonym = match mint_pseudonym() {
                Ok(pseudonym) => pseudonym,
                Err(error) => {
                    tracing::error!(error = %error, "pseudonym could not be minted");
                    return AppError::Internal.into_response();
                }
            };
            match accounts
                .create_identity_account(&pseudonym, DISCORD_PROVIDER, &subject, state.now())
                .await
            {
                Ok(id) => match accounts.find_by_id(id).await {
                    Ok(Some(account)) => account,
                    _ => return AppError::Internal.into_response(),
                },
                Err(error) => {
                    tracing::error!(error = %error, "discord account could not be created");
                    return AppError::Internal.into_response();
                }
            }
        }
        Err(error) => {
            tracing::error!(error = %error, "identity lookup failed");
            return AppError::Internal.into_response();
        }
    };

    let who = match Pseudonym::parse(&account.pseudonym) {
        Ok(pseudonym) => pseudonym,
        Err(error) => {
            tracing::error!(error = %error, "stored pseudonym is not one");
            return AppError::Internal.into_response();
        }
    };
    let ttl = state.settings.security.session_ttl_secs;
    let issued = match state
        .sessions
        .create(who, AuthLevel::Authenticated, vec![AuthMethod::Oidc], ttl)
        .await
    {
        Ok(issued) => issued,
        Err(error) => {
            tracing::error!(error = %error, "session could not be issued after discord sign-in");
            return AppError::Internal.into_response();
        }
    };

    // **A first sign-in lands on the profile step, not on the page that asked.** An account created here has no name
    // and no date of birth yet, and every other page is gated behind them; honouring `next` would bounce the browser
    // off /welcome and back again. A finished account keeps its return path, which is how an editor's approval keeps
    // its code.
    let target = if account.profile_complete() {
        pending.next.as_deref().unwrap_or("/home")
    } else {
        "/welcome"
    };
    let mut response = Redirect::to(target).into_response();
    if let Ok(cookie) = session_cookie(&issued.token, ttl) {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    if let Ok(hint) = viewer_hint_cookie() {
        response.headers_mut().append(header::SET_COOKIE, hint);
    }
    if let Ok(cleared) = clear_cookie() {
        response.headers_mut().append(header::SET_COOKIE, cleared);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn pending_from(headers: &HeaderMap, key: &crate::crypto::LocalKey) -> Option<Pending> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        if name == OAUTH_COOKIE {
            Pending::parse(value, key)
        } else {
            None
        }
    })
}

fn notice(state: &AppState, key: &str, status: StatusCode) -> Response {
    let locale = state.i18n.default_locale();
    let markup = notice_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        "auth.signin.title",
        key,
    )
    .into_string();
    let mut response = (status, axum::response::Html(markup)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f04_a_missing_cookie_is_not_a_pending_sign_in() {
        let key = crate::crypto::LocalKey::generate().expect("key");
        assert!(pending_from(&HeaderMap::new(), &key).is_none());
    }
}
