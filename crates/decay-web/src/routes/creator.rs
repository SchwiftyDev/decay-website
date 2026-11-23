//! The creator dashboard (A5 live panel, A6 analytics). One page, owner only.
//!
//! The page names a handle, resolves it through the catalogue's `experience` row, and refuses unless the signed-in
//! account owns it. A stranger gets the same 404 as a handle that does not exist, so the page is not an existence oracle.
//! Live counts come from the presence ledger and are split into play and editor sessions; daily numbers come from
//! `game_daily`, never from the client's word.
//!
//! @requirements F-11, F-12

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::analytics::{AnalyticsStore, PgAnalytics};
use crate::error::AppError;
use crate::render::civil_date;
use crate::routes::device::{current_session_checked, locale};
use crate::templates::{AnalyticsDay, AnalyticsView, analytics_page};

/// Render the owner's dashboard for one handle.
pub async fn analytics_endpoint(
    State(state): State<AppState>,
    Path(handle): Path<String>,
    headers: HeaderMap,
) -> Response {
    let locale = locale(&state, &headers);
    let (_token, session) = match current_session_checked(&state, &headers).await {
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
    let experience = match analytics.experience_for_handle(&handle).await {
        Ok(Some(experience)) => experience,
        Ok(None) => return AppError::NotFound.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "experience could not be read for a creator dashboard");
            return AppError::Unavailable.into_response();
        }
    };
    if experience.account_id != account.id {
        return AppError::NotFound.into_response();
    }
    let now = state.now();
    let players = match state.presence.count_role(experience.id, false, now).await {
        Ok(count) => count,
        Err(error) => {
            tracing::error!(error = %error, "player presence could not be counted");
            return AppError::Unavailable.into_response();
        }
    };
    let editors = match state.presence.count_role(experience.id, true, now).await {
        Ok(count) => count,
        Err(error) => {
            tracing::error!(error = %error, "editor presence could not be counted");
            return AppError::Unavailable.into_response();
        }
    };
    let rows = match analytics.days(experience.id, 30).await {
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
        handle: experience.handle,
        players_now: players,
        editors_now: editors,
        days,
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
