//! `/experiences`, `/experiences/{handle}` and `/experiences/{handle}/play` (F-27).
//!
//! The list is the public read of the publish path: visible experiences only, in handle order, one page at a time.
//! One experience's page adds its stored documents and, when it is visible and the visitor is signed in, the form
//! that mints a launch code. The handoff page is server-rendered on purpose: a code minted with JavaScript is a code
//! that does not work with the script block, and this one is a single form post away.
//!
//! Nothing here reads object bytes. The website names what is stored (hash and size) and hands the launcher a code;
//! the bytes are fetched by the client that can verify them, which is the only party that can check the hash.
//!
//! @requirements F-27

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::experiences::{
    ExperienceCursor, ExperienceDetail, PAGE_LIMIT, PgExperiences, handle_ok, playable, visible_to,
};
use crate::error::AppError;
use crate::ids::ExperienceId;
use crate::play::{self, Origin};
use crate::render::civil_date;
use crate::routes::catalog::viewer_account;
use crate::routes::device::{current_session_checked, locale};
use crate::routes::not_found::not_found_response;
use crate::templates::{
    CatalogOwner, ExperienceCardView, ExperienceDetailView, ExperienceDocumentRow, ExperiencesView,
    PlayHandoffView, experience_detail_page, experiences_page, play_handoff_page,
};

/// The query string the list accepts.
#[derive(Debug, Deserialize)]
pub struct BrowseParams {
    /// Where the previous page stopped.
    cursor: Option<String>,
}

/// `GET /experiences`: every visible experience, one page at a time.
pub async fn list_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<BrowseParams>,
) -> Response {
    let locale = locale(&state, &headers);
    let Some(db) = state.db.as_ref() else {
        // Without a database there are no experiences. An empty list is the honest page, and the same one an empty
        // catalogue renders.
        let view = ExperiencesView::default();
        return respond(
            locale,
            experiences_page(locale, &state.i18n, &state.asset_urls, &view),
            StatusCode::OK,
        );
    };
    let after = params.cursor.as_deref().and_then(ExperienceCursor::parse);
    let cards = match PgExperiences::new(db.pool().clone())
        .page(after.as_ref(), PAGE_LIMIT)
        .await
    {
        Ok(cards) => cards,
        Err(error) => {
            tracing::error!(error = %error, "experience page could not be read");
            return AppError::Unavailable.into_response();
        }
    };
    // A full page means there may be another one; the last handle is where the next page starts.
    let next = if cards.len() == PAGE_LIMIT {
        cards
            .last()
            .and_then(|card| ExperienceCursor::new(&card.handle))
            .map(|cursor| format!("/experiences?cursor={}", cursor.encode()))
    } else {
        None
    };
    let view = ExperiencesView {
        cards: cards.iter().map(card_view).collect(),
        next,
    };
    respond(
        locale,
        experiences_page(locale, &state.i18n, &state.asset_urls, &view),
        StatusCode::OK,
    )
}

/// `GET /experiences/{handle}`: one experience, its documents and its launch form.
pub async fn detail_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Response {
    let Some(detail) = read_visible(&state, &handle, &headers).await else {
        return missing(&state, &headers, &handle);
    };
    let locale = locale(&state, &headers);
    let viewer = viewer_account(&state, &headers).await;
    let owner = viewer == Some(detail.account_id);
    if !visible_to(&detail.moderation, owner) {
        return missing(&state, &headers, &handle);
    }
    let csrf = if playable(&detail.moderation) {
        launch_form_token(&state, &headers).await
    } else {
        None
    };
    let view = detail_view(&detail, csrf, owner);
    respond(
        locale,
        experience_detail_page(locale, &state.i18n, &state.asset_urls, &view),
        StatusCode::OK,
    )
}

/// What the launch form posts: the session-bound CSRF token and nothing else.
#[derive(Debug, Deserialize)]
pub struct PlayForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
}

/// `POST /experiences/{handle}/play`: mint one launch code and show it, server-rendered.
pub async fn play_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
    Form(form): Form<PlayForm>,
) -> Response {
    let locale = locale(&state, &headers);
    let Some((token, session)) = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
    else {
        return redirect_no_store(&format!("/experiences/{}", handle.trim()));
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        return AppError::BadRequest.into_response();
    }
    let Some(detail) = read_visible(&state, &handle, &headers).await else {
        return missing(&state, &headers, &handle);
    };
    if !visible_to(&detail.moderation, false) {
        return missing(&state, &headers, &handle);
    }
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        tracing::error!("server.base_url is not a usable launch origin");
        return AppError::Unavailable.into_response();
    };
    match play::mint(
        state.launch_codes.as_ref(),
        ExperienceId::new(detail.id),
        session.subject,
        &origin,
        state.now(),
    )
    .await
    {
        Ok(ticket) => {
            let view = PlayHandoffView {
                handle: detail.handle.clone(),
                code: ticket.code.expose().to_owned(),
                deep_link: ticket.deep_link(),
                expires_in: play::TICKET_TTL_SECS,
            };
            respond(
                locale,
                play_handoff_page(locale, &state.i18n, &state.asset_urls, &view),
                StatusCode::OK,
            )
        }
        Err(error) => {
            tracing::error!(error = %error, "launch ticket could not be minted from an experience page");
            AppError::Unavailable.into_response()
        }
    }
}

/// The row, when the handle is well formed and the experience exists and is not removed.
async fn read_visible(
    state: &AppState,
    handle: &str,
    _headers: &HeaderMap,
) -> Option<ExperienceDetail> {
    let handle = handle.trim();
    if !handle_ok(handle) {
        return None;
    }
    let db = state.db.as_ref()?;
    match PgExperiences::new(db.pool().clone()).find(handle).await {
        Ok(detail) => detail,
        Err(error) => {
            tracing::error!(error = %error, "experience could not be read");
            None
        }
    }
}

/// A CSRF token for the launch form, only when a session exists and the account is finished.
async fn launch_form_token(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let (token, session) = current_session_checked(state, headers).await.ok()??;
    let db = state.db.as_ref()?;
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(_)) => state.csrf.issue(token.hash().as_bytes(), state.now()).ok(),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for an experience page");
            None
        }
    }
}

fn detail_view(
    detail: &ExperienceDetail,
    csrf: Option<String>,
    owner: bool,
) -> ExperienceDetailView {
    let owner_link = CatalogOwner {
        name: detail
            .owner_name
            .clone()
            .or_else(|| detail.owner_handle.clone())
            .unwrap_or_else(|| format!("Account {}", detail.owner_number)),
        href: detail
            .owner_handle
            .as_deref()
            .map(|handle| format!("/users/{}/{handle}", detail.owner_number)),
    };
    ExperienceDetailView {
        handle: detail.handle.clone(),
        owner: Some(owner_link),
        hidden: detail.moderation != "visible" && owner,
        published: detail.published_ms.map(day),
        created: day(detail.created_ms),
        bytes: detail.bytes.to_string(),
        documents: detail
            .documents
            .iter()
            .map(|document| ExperienceDocumentRow {
                hash: document.hash.clone(),
                bytes: document.bytes.to_string(),
                committed: day(document.committed_ms),
            })
            .collect(),
        playable: playable(&detail.moderation),
        csrf,
    }
}

fn card_view(card: &crate::data::experiences::ExperienceCard) -> ExperienceCardView {
    ExperienceCardView {
        href: format!("/experiences/{}", card.handle),
        handle: card.handle.clone(),
        owner: Some(CatalogOwner {
            name: card
                .owner_name
                .clone()
                .or_else(|| card.owner_handle.clone())
                .unwrap_or_else(|| format!("Account {}", card.owner_number)),
            href: card
                .owner_handle
                .as_deref()
                .map(|handle| format!("/users/{}/{handle}", card.owner_number)),
        }),
        published: card.published_ms.map(day),
        documents: card.documents,
        bytes: card.bytes.to_string(),
    }
}

/// The stores keep unix seconds; a page names a civil day.
fn day(seconds: i64) -> String {
    civil_date(u64::try_from(seconds).unwrap_or(0).saturating_mul(1_000))
}

fn missing(state: &AppState, headers: &HeaderMap, handle: &str) -> Response {
    not_found_response(
        state,
        headers,
        Some(&format!("/experiences/{}", handle.trim())),
    )
}

fn redirect_no_store(target: &str) -> Response {
    let mut response = axum::response::Redirect::to(target).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn respond(locale: crate::i18n::Locale, markup: maud::Markup, status: StatusCode) -> Response {
    let mut response = (status, Html(markup.into_string())).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        headers.insert(header::CONTENT_LANGUAGE, value);
    }
    headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
