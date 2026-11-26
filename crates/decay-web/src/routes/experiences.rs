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
        // Forbidden, not BadRequest: `http/csrf.rs` defines a missing or mismatched token as a
        // forbidden response, and a 400 here made this the one mutating route whose refusal a
        // client had to guess at. The other eight branches answer 403; this one was missed
        // because it lives beside the experience page rather than in the friends/catalog sweep.
        return AppError::Forbidden.into_response();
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
            // Recorded here as well as on the API route, because this is the path a person actually presses:
            // an attempt that only the JSON endpoint knew about would make every real click read `unknown`.
            if let Err(error) = state.launch_attempts.issue(&ticket, state.now()) {
                tracing::error!(error = %error, "launch attempt could not be recorded");
                return AppError::Unavailable.into_response();
            }
            let view = PlayHandoffView {
                handle: detail.handle.clone(),
                code: ticket.code.expose().to_owned(),
                deep_link: ticket.deep_link(),
                expires_in: play::TICKET_TTL_SECS,
                attempt: ticket.attempt.clone(),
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

/// What the page asked about.
#[derive(Debug, serde::Deserialize)]
pub struct PlayStatusQuery {
    /// The attempt the handoff page named.
    pub attempt: String,
}

/// What became of a launch this page asked for. A GET rather than a POST, because the whole point is that it
/// can be pressed again: no JS, no spinner that never stops, no second code minted by a refresh.
///
/// It reveals one sentence about one attempt. The attempt id is unguessable, expires with the interaction, and
/// authorises nothing — it cannot redeem, cannot name an account and cannot open a game.
pub async fn play_status_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
    axum::extract::Query(query): axum::extract::Query<PlayStatusQuery>,
) -> Response {
    let locale = locale(&state, &headers);
    let attempt = query.attempt.trim();
    if attempt.len() < 16 || attempt.len() > 64 {
        return AppError::BadRequest.into_response();
    }
    let status = match state.launch_attempts.read(attempt, state.now()) {
        Ok(status) => status,
        Err(error) => {
            tracing::error!(error = %error, "a launch attempt could not be read for its page");
            return AppError::Unavailable.into_response();
        }
    };
    let view = crate::templates::PlayStatusView {
        handle: handle.trim().to_owned(),
        attempt: attempt.to_owned(),
        sentence: status_sentence_key(status),
        // Only the one state has an action. Every other sentence is already the answer, and a link on a page that
        // has finished would be an invitation to press it again.
        resume_href: matches!(status, play::LaunchStatus::NeedsSignIn).then(|| {
            format!(
                "/experiences/{}/play/resume?attempt={}",
                handle.trim(),
                attempt
            )
        }),
    };
    respond(
        locale,
        crate::templates::play_status_page(locale, &state.i18n, &state.asset_urls, &view),
        StatusCode::OK,
    )
}

/// `GET /experiences/{handle}/play/resume?attempt=…`: finish a launch after signing in.
///
/// **The one state that used to be a dead end.** `needs-sign-in` is what a machine with no device chain reports,
/// and the page could only say "sign in, then press Play again" — which loses the click and, worse, the place: the
/// attempt's minute runs out while the player is signing in, so pressing Play again was the *only* way forward.
/// This route carries the same attempt through the sign-in instead. The session says who is here, the attempt says
/// what they asked for, and a fresh code is minted behind the **same attempt id**, so the page they come back to is
/// still watching the launch they started.
///
/// It is a page rather than a JSON endpoint because this site has no JavaScript: a `POST /v1/play/resume` would
/// answer a browser with JSON it cannot render. The launcher never needs that endpoint either — it already holds the
/// code it would be given.
///
/// Three refusals, and each one names itself: no session (sent to sign in and back), an attempt that belongs to
/// another account (403, because a resume must not be a way to have somebody else's launch minted for you), and a
/// handle that does not match the attempt's experience (404, so an attempt cannot be pointed at a different page).
pub async fn play_resume_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
    Query(query): Query<PlayStatusQuery>,
) -> Response {
    let locale = locale(&state, &headers);
    let attempt = query.attempt.trim().to_owned();
    if attempt.len() < 16 || attempt.len() > 64 {
        return AppError::BadRequest.into_response();
    }
    let Some((_token, session)) = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
    else {
        // Back here afterwards. No encoding is needed: `safe_next` accepts `?` and `=`, and the query parser splits
        // on `&`, so the inner path arrives whole.
        return redirect_no_store(&format!(
            "/login?next=/experiences/{}/play/resume?attempt={}",
            handle.trim(),
            attempt
        ));
    };
    let binding = match state.launch_attempts.binding(&attempt, state.now()) {
        Ok(binding) => binding,
        Err(error) => {
            tracing::error!(error = %error, "a launch attempt could not be read for a resume");
            return AppError::Unavailable.into_response();
        }
    };
    let Some((experience, owner)) = binding else {
        // Expired or never issued: the same sentence the status page would give, because it is the same fact.
        let view = crate::templates::PlayStatusView {
            handle: handle.trim().to_owned(),
            attempt,
            sentence: status_sentence_key(play::LaunchStatus::Expired),
            resume_href: None,
        };
        return respond(
            locale,
            crate::templates::play_status_page(locale, &state.i18n, &state.asset_urls, &view),
            StatusCode::OK,
        );
    };
    if owner != session.subject {
        return AppError::Forbidden.into_response();
    }
    let Some(detail) = read_visible(&state, &handle, &headers).await else {
        return missing(&state, &headers, &handle);
    };
    if detail.id != experience.into_inner() {
        return missing(&state, &headers, &handle);
    }
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        tracing::error!("server.base_url is not a usable launch origin");
        return AppError::Unavailable.into_response();
    };
    match play::mint(
        state.launch_codes.as_ref(),
        experience,
        owner,
        &origin,
        state.now(),
    )
    .await
    {
        Ok(ticket) => {
            if let Err(error) =
                state
                    .launch_attempts
                    .reissue(&attempt, ticket.code.hash(), state.now())
            {
                tracing::error!(error = %error, "a resumed launch could not be reissued");
                return AppError::Unavailable.into_response();
            }
            let view = PlayHandoffView {
                handle: detail.handle.clone(),
                code: ticket.code.expose().to_owned(),
                deep_link: ticket.deep_link(),
                expires_in: play::TICKET_TTL_SECS,
                attempt: attempt.clone(),
            };
            respond(
                locale,
                play_handoff_page(locale, &state.i18n, &state.asset_urls, &view),
                StatusCode::OK,
            )
        }
        Err(error) => {
            tracing::error!(error = %error, "a resumed launch could not be minted");
            AppError::Unavailable.into_response()
        }
    }
}

/// The one sentence a state is. A key rather than text, so the sentence lives with every other sentence the
/// site says and a new state is a compile error here rather than a page that renders nothing.
fn status_sentence_key(status: play::LaunchStatus) -> &'static str {
    match status {
        play::LaunchStatus::Created => "experiences.play_waiting",
        play::LaunchStatus::Redeemed | play::LaunchStatus::Launching => "experiences.play_redeemed",
        play::LaunchStatus::Started => "experiences.play_started",
        play::LaunchStatus::Refused => "experiences.play_refused",
        play::LaunchStatus::NeedsSignIn => "experiences.play_signin",
        play::LaunchStatus::Expired => "experiences.play_expired",
        play::LaunchStatus::Unknown => "experiences.play_unknown",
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

pub(crate) fn card_view(card: &crate::data::experiences::ExperienceCard) -> ExperienceCardView {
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
