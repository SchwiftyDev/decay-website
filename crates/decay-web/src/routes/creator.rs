//! The creator dashboard (A5 live panel, A6 analytics). One page, owner only.
//!
//! The page names a handle, resolves it through the market's `game` row, and refuses unless the signed-in
//! account owns it. A stranger gets the same 404 as a handle that does not exist, so the page is not an existence oracle.
//! Live counts come from the presence ledger and are split into play and editor sessions; daily numbers come from
//! `game_daily`, never from the client's word.
//!
//! @requirements F-11, F-12

use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::analytics::{AnalyticsStore, PgAnalytics};
use crate::data::publish::{ManifestHead, Manifests};
use crate::error::AppError;
use crate::ids::GameId;
use crate::render::civil_date;
use crate::routes::device::{current_session_checked, locale};
use crate::templates::{AnalyticsDay, AnalyticsView, analytics_page};

/// The body a rename carries: the form token and the handle the owner typed.
#[derive(Debug, Deserialize)]
pub struct RenameBody {
    /// The form's token, minted with the session.
    pub csrf_token: String,
    /// The new handle, exactly as typed. The shape is the column's `CHECK`, not a second rule here.
    pub handle: String,
}

/// Move the owner's game to another handle (I7).
///
/// A rename changes only the public address: the game number never moves, so a saved link to `/games/1/<old>` still
/// resolves through the number after the handle it names is gone. The session and the ownership test are the same ones
/// the dashboard uses, and a stranger gets the dashboard's 404 rather than a 403 that would confirm the name exists.
pub async fn rename_endpoint(
    State(state): State<AppState>,
    Path(handle): Path<String>,
    headers: HeaderMap,
    Form(body): Form<RenameBody>,
) -> Response {
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Redirect::to("/login").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a rename");
            return AppError::Unavailable.into_response();
        }
    };
    let now = state.now();
    if !state
        .csrf
        .verify(&body.csrf_token, token.hash().as_bytes(), now)
    {
        return AppError::Forbidden.into_response();
    }
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a rename");
            return AppError::Unavailable.into_response();
        }
    };
    let analytics = PgAnalytics::new(db.pool().clone());
    let game = match analytics.game_for_handle(&handle).await {
        Ok(Some(game)) => game,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "game could not be read for a rename");
            return AppError::Unavailable.into_response();
        }
    };
    if game.account_id != account.id {
        return AppError::NotFound.into_response();
    }
    let games = crate::data::games::PgGames::new(db.pool().clone());
    match games
        .rename(account.id, game.id.into_inner(), body.handle.trim())
        .await
    {
        Ok(crate::data::games::RenameOutcome::Renamed { handle }) => {
            // The game's page path carries the handle, so a rename changes a public page's address.
            state.site_refresh.notify_waiters();
            Redirect::to(&format!("/creators/{handle}/analytics")).into_response()
        }
        Ok(crate::data::games::RenameOutcome::Taken) => (
            StatusCode::CONFLICT,
            axum::Json(json!({
                "status": "taken",
                "cause": "another live game already answers to that handle",
            })),
        )
            .into_response(),
        Ok(crate::data::games::RenameOutcome::Invalid) => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({
                "status": "invalid",
                "cause": "a handle is 3-32 characters: a letter or digit, then lower-case letters, digits, dashes or underscores",
            })),
        )
            .into_response(),
        Ok(crate::data::games::RenameOutcome::NotFound) => AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "the game handle could not be changed");
            AppError::Unavailable.into_response()
        }
    }
}

/// The dashboard's publish facts: the head (for the rollback form) and a token for it.
///
/// A head the store cannot answer is not worth failing the whole page over - the rollback section says there is nothing
/// to go back to. A token that cannot be minted is different: without it the form would be a `403` for the owner, so the
/// page refuses rather than offering a control that cannot work.
async fn rollback_form(
    state: &AppState,
    game: GameId,
    binding: &[u8],
    now: i64,
) -> Result<(Option<ManifestHead>, String), AppError> {
    let Some(db) = state.db.as_ref() else {
        return Err(AppError::NotFound);
    };
    let head = match Manifests::new(db.pool().clone())
        .head(game.into_inner())
        .await
    {
        Ok(head) => head,
        Err(error) => {
            tracing::error!(error = %error, "publish head could not be read for the creator dashboard");
            None
        }
    };
    match state.csrf.issue(binding, now) {
        Ok(csrf) => Ok((head, csrf)),
        Err(error) => {
            tracing::error!(error = %error, "csrf token could not be minted for a creator dashboard");
            Err(AppError::Unavailable)
        }
    }
}

/// Render the owner's dashboard for one handle.
pub async fn analytics_endpoint(
    State(state): State<AppState>,
    Path(handle): Path<String>,
    headers: HeaderMap,
) -> Response {
    let locale = locale(&state, &headers);
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Redirect::to("/login").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a creator dashboard");
            return AppError::Unavailable.into_response();
        }
    };
    let Some(db) = state.db.as_ref() else {
        return AppError::NotFound.into_response();
    };
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a creator dashboard");
            return AppError::Unavailable.into_response();
        }
    };
    let analytics = PgAnalytics::new(db.pool().clone());
    let game = match analytics.game_for_handle(&handle).await {
        Ok(Some(game)) => game,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "game could not be read for a creator dashboard");
            return AppError::Unavailable.into_response();
        }
    };
    if game.account_id != account.id {
        return AppError::NotFound.into_response();
    }
    let now = state.now();
    let (head, csrf) = match rollback_form(&state, game.id, token.hash().as_bytes(), now).await {
        Ok(found) => found,
        Err(error) => return error.into_response(),
    };
    let players = match state.presence.count_role(game.id, false, now).await {
        Ok(count) => count,
        Err(error) => {
            tracing::error!(error = %error, "player presence could not be counted");
            return AppError::Unavailable.into_response();
        }
    };
    let editors = match state.presence.count_role(game.id, true, now).await {
        Ok(count) => count,
        Err(error) => {
            tracing::error!(error = %error, "editor presence could not be counted");
            return AppError::Unavailable.into_response();
        }
    };
    let rows = match analytics.days(game.id, 30).await {
        Ok(rows) => rows,
        Err(error) => {
            tracing::error!(error = %error, "analytics days could not be read");
            return AppError::Unavailable.into_response();
        }
    };
    let days = rows
        .into_iter()
        .map(|row| AnalyticsDay {
            day: civil_date(
                u64::try_from(row.day)
                    .unwrap_or(0)
                    .saturating_mul(86_400)
                    .saturating_mul(1_000),
            ),
            sessions: row.sessions,
            players: row.players,
            playtime_minutes: row.playtime_ms.div_euclid(60_000),
            peak: row.peak,
            crashes: row.crashes,
            refusals: row.refusals,
            median_minutes: row.median_ms.div_euclid(60_000),
        })
        .collect();
    let view = AnalyticsView {
        handle: game.handle,
        players_now: players,
        editors_now: editors,
        days,
        head: head.as_ref().map(|head| head.manifest.clone()),
        previous: head.and_then(|head| head.previous),
        csrf,
    };
    let markup = analytics_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    let mut response = (StatusCode::OK, Html(markup)).into_response();
    let out = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        out.insert(header::CONTENT_LANGUAGE, value);
    }
    out.insert(header::VARY, HeaderValue::from_static("accept-language"));
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
