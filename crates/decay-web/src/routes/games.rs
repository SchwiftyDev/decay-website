//! `/games`, `/games/{handle}` and `/games/{handle}/play` (F-27).
//!
//! The list is the public read of the publish path: visible games only, in handle order, one page at a time.
//! One game's page adds its stored documents and, when it is visible and the visitor is signed in, the form
//! that mints a launch code. The handoff page is server-rendered on purpose: a code minted with JavaScript is a code
//! that does not work with the script block, and this one is a single form post away.
//!
//! Nothing here reads object bytes. The website names what is stored (hash and size) and hands the launcher a code;
//! the bytes are fetched by the client that can verify them, which is the only party that can check the hash.
//!
//! @requirements F-27

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::games::{
    CreateOutcome, GameCursor, GameDetail, PAGE_LIMIT, PgGames, handle_ok, playable, visible_to,
};
use crate::error::AppError;
use crate::ids::GameId;
use crate::play::{self, Origin};
use crate::render::civil_date;
use crate::routes::device::{current_session_checked, locale};
use crate::routes::market::viewer_account;
use crate::routes::not_found::not_found_response;
use crate::servers;
use crate::templates::{
    ClaimView, GameCardView, GameDetailView, GameDocumentRow, GamesView, MarketOwner,
    PlayHandoffView, game_detail_page, games_page, play_handoff_page,
};

/// The query string the list accepts.
#[derive(Debug, Deserialize)]
pub struct BrowseParams {
    /// Where the previous page stopped.
    cursor: Option<String>,
}

/// `GET /games`: every visible game, one page at a time.
///
/// The page also carries the claim form when the visitor is signed in, because the creator path's first step
/// belongs where its result is listed. `POST /games` is the same path's other verb (see [`claim_endpoint`]).
pub async fn list_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<BrowseParams>,
) -> Response {
    let after = params.cursor.as_deref().and_then(GameCursor::parse);
    // A token is issued only when there is an account to claim for; the form is not offered to a visitor who would
    // only be sent to sign in by pressing it.
    let claim = match current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
    {
        Some((token, session)) if ready_account(&state, session.subject.as_str()).await => {
            claim_form(&state, token.hash().as_bytes(), "", None)
        }
        _ => None,
    };
    render_list(
        &state,
        locale(&state, &headers),
        after.as_ref(),
        claim,
        StatusCode::OK,
    )
    .await
}

/// The list page, as the GET renders it and as a refused claim re-renders it.
async fn render_list(
    state: &AppState,
    locale: crate::i18n::Locale,
    after: Option<&GameCursor>,
    claim: Option<ClaimView>,
    status: StatusCode,
) -> Response {
    let Some(db) = state.db.as_ref() else {
        // Without a database there are no games. An empty list is the honest page, and the same one an empty
        // market renders.
        let view = GamesView {
            claim,
            ..GamesView::default()
        };
        return render(locale, state, &view, status);
    };
    let cards = match PgGames::new(db.pool().clone())
        .page(after, PAGE_LIMIT)
        .await
    {
        Ok(cards) => cards,
        Err(error) => {
            tracing::error!(error = %error, "game page could not be read");
            return AppError::Unavailable.into_response();
        }
    };
    // A full page means there may be another one; the last handle is where the next page starts.
    let next = if cards.len() == PAGE_LIMIT {
        cards
            .last()
            .and_then(|card| GameCursor::new(&card.handle))
            .map(|cursor| format!("/games?cursor={}", cursor.encode()))
    } else {
        None
    };
    let view = GamesView {
        cards: cards.iter().map(card_view).collect(),
        next,
        claim,
    };
    render(locale, state, &view, status)
}

fn render(
    locale: crate::i18n::Locale,
    state: &AppState,
    view: &GamesView,
    status: StatusCode,
) -> Response {
    respond(
        locale,
        games_page(locale, &state.i18n, &state.asset_urls, view),
        status,
    )
}

/// The claim form, with a token bound to the session and whatever the last attempt left behind.
fn claim_form(
    state: &AppState,
    token_hash: &[u8],
    handle: &str,
    refusal: Option<&'static str>,
) -> Option<ClaimView> {
    state
        .csrf
        .issue(token_hash, state.now())
        .ok()
        .map(|csrf| ClaimView {
            csrf,
            handle: handle.to_owned(),
            refusal,
        })
}

/// Whether the session names an account. The viewer guard already sends an unfinished profile to `/welcome`, so
/// the account existing is the whole question a form needs answered.
async fn ready_account(state: &AppState, subject: &str) -> bool {
    let Some(db) = state.db.as_ref() else {
        return false;
    };
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(subject)
        .await
    {
        Ok(found) => found.is_some(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a claim form");
            false
        }
    }
}

/// What the claim form posts: the session-bound token and the name, and nothing else.
///
/// The token is optional here rather than required by the extractor: a form post with no token must be the CSRF
/// refusal (403), and a required field would make the extractor answer 422 before any handler saw it.
#[derive(Debug, Deserialize)]
pub struct ClaimForm {
    /// Session-bound CSRF token.
    pub csrf_token: Option<String>,
    /// The name to claim, as the creator typed it.
    pub handle: String,
}

/// `POST /games`: claim a name from the list page.
///
/// **The step had a JSON route and no door a person could open.** `/v1/games` is what an editor or a script
/// calls; the site had no form anywhere that wrote the first row of the publish chain, so a creator with a browser
/// could sign up and still have no name to publish to. This is the same act through the site's own door: session,
/// the CSRF token in the body, and a rendered answer.
///
/// A refusal re-renders the list with the reason and the name still typed. A creator told "conflict" over an empty
/// box has to remember what they wrote, and the list is where the form lives.
pub async fn claim_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<ClaimForm>,
) -> Response {
    let locale = locale(&state, &headers);
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let Some((token, session)) = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
    else {
        return redirect_no_store("/login?next=/games");
    };
    // Header or body, the same two places every other form write accepts it, and Forbidden either way: `http/csrf.rs`
    // defines a missing or mismatched token as forbidden, so a 400 here would make this the one mutating page a
    // client had to guess at.
    if crate::http::csrf::require(
        &state.csrf,
        &headers,
        token.hash().as_bytes(),
        form.csrf_token.as_deref(),
        state.now(),
    )
    .is_err()
    {
        return AppError::Forbidden.into_response();
    }
    let handle = form.handle.trim().to_ascii_lowercase();
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return redirect_no_store("/login?next=/games"),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a claim from the page");
            return AppError::Unavailable.into_response();
        }
    };
    let outcome = PgGames::new(db.pool().clone())
        .create(account.id, &handle, state.now())
        .await;
    match outcome {
        Ok(CreateOutcome::Created { number, .. }) => {
            redirect_no_store(&format!("/games/{number}/{handle}"))
        }
        Ok(CreateOutcome::Taken) => {
            let claim = claim_form(
                &state,
                token.hash().as_bytes(),
                &handle,
                Some("games.claim_taken"),
            );
            render_list(&state, locale, None, claim, StatusCode::CONFLICT).await
        }
        Ok(CreateOutcome::OverLimit { .. }) => {
            let claim = claim_form(
                &state,
                token.hash().as_bytes(),
                &handle,
                Some("games.claim_limit"),
            );
            render_list(&state, locale, None, claim, StatusCode::CONFLICT).await
        }
        Ok(CreateOutcome::Invalid) => {
            let claim = claim_form(
                &state,
                token.hash().as_bytes(),
                &handle,
                Some("games.claim_invalid"),
            );
            render_list(&state, locale, None, claim, StatusCode::BAD_REQUEST).await
        }
        Err(error) => {
            tracing::error!(error = %error, "a claim from the page could not be written");
            AppError::Unavailable.into_response()
        }
    }
}

/// `GET /games/{number}/{handle}`: one game, its documents and its launch form.
///
/// The name in the path is cosmetic. A game is addressed by its number, the way a profile is, so a rename does not
/// move the page and a page whose name and row disagree still opens the row the number names.
pub async fn detail_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((number, _name)): Path<(i64, String)>,
) -> Response {
    render_detail(&state, &headers, read_number(&state, number).await).await
}

/// The page both address shapes render. One body, so the numbered URL and the named one cannot drift.
async fn render_detail(
    state: &AppState,
    headers: &HeaderMap,
    detail: Option<GameDetail>,
) -> Response {
    let Some(detail) = detail else {
        return missing(state, headers, "/games");
    };
    let locale = locale(state, headers);
    let viewer = viewer_account(state, headers).await;
    let owner = viewer == Some(detail.account_id);
    if !visible_to(&detail.moderation, owner) {
        return missing(state, headers, &game_path(detail.number, &detail.handle));
    }
    let csrf = if playable(&detail.moderation) {
        launch_form_token(state, headers).await
    } else {
        None
    };
    let servers = servers_for(state, &detail).await;
    let view = detail_view(&detail, csrf, owner, servers);
    respond(
        locale,
        game_detail_page(locale, &state.i18n, &state.asset_urls, &view),
        StatusCode::OK,
    )
}

/// `GET /games/{handle}` and its launch children: the address before games were numbered. One permanent
/// redirect, because there is one page and the number is what names it.
pub async fn legacy_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    Path(rest): Path<String>,
) -> Response {
    let rest = rest.trim_matches('/');
    let mut parts = rest.splitn(3, '/');
    let handle = parts.next().unwrap_or("").trim();
    let tail = rest[handle.len()..].trim_start_matches('/');
    let Some(detail) = read_visible(&state, handle, &headers).await else {
        return missing(&state, &headers, "/games");
    };
    let mut target = game_path(detail.number, &detail.handle);
    if !tail.is_empty() {
        target.push('/');
        target.push_str(tail);
    }
    if let Some(query) = uri.query() {
        target.push('?');
        target.push_str(query);
    }
    axum::response::Redirect::permanent(&target).into_response()
}

/// `GET /games`: the list's old address.
pub async fn legacy_list_endpoint() -> Response {
    axum::response::Redirect::permanent("/games").into_response()
}

/// What the launch form posts: the session-bound CSRF token and nothing else.
#[derive(Debug, Deserialize)]
pub struct PlayForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
}

/// `POST /games/{handle}/play`: mint one launch code and show it, server-rendered.
pub async fn play_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((number, _name)): Path<(i64, String)>,
    Form(form): Form<PlayForm>,
) -> Response {
    let locale = locale(&state, &headers);
    let Some((token, session)) = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
    else {
        return redirect_no_store(&format!("/games/{number}"));
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        // Forbidden, not BadRequest: `http/csrf.rs` defines a missing or mismatched token as a
        // forbidden response, and a 400 here made this the one mutating route whose refusal a
        // client had to guess at. The other eight branches answer 403; this one was missed
        // because it lives beside the game page rather than in the friends/market sweep.
        return AppError::Forbidden.into_response();
    }
    let Some(detail) = read_number(&state, number).await else {
        return missing(&state, &headers, &format!("/games/{number}"));
    };
    if !visible_to(&detail.moderation, false) {
        return missing(&state, &headers, &game_path(detail.number, &detail.handle));
    }
    if let Some(refusal) = crate::routes::play::admit_launch(&state, &session.subject).await {
        return refusal;
    }
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        tracing::error!("server.base_url is not a usable launch origin");
        return AppError::Unavailable.into_response();
    };
    match play::mint(
        state.launch_codes.as_ref(),
        GameId::new(detail.id),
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
                number: detail.number,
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
            tracing::error!(error = %error, "launch ticket could not be minted from a game page");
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
    Path((number, name)): Path<(i64, String)>,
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
    status_page_response(&state, locale, number, &name, attempt, status)
}

/// The status page, built in one place: the attempt's sentence, the one action it can offer, and the links back.
fn status_page_response(
    state: &AppState,
    locale: crate::i18n::Locale,
    number: i64,
    name: &str,
    attempt: &str,
    status: play::LaunchStatus,
) -> Response {
    let view = crate::templates::PlayStatusView {
        number,
        handle: name.trim().to_owned(),
        attempt: attempt.to_owned(),
        sentence: status_sentence_key(status),
        // Only the one state has an action. Every other sentence is already the answer, and a link on a page that
        // has finished would be an invitation to press it again.
        resume_href: matches!(status, play::LaunchStatus::NeedsSignIn).then(|| {
            format!(
                "/games/{number}/{}/play/resume?attempt={}",
                name.trim(),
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

/// `GET /games/{handle}/play/resume?attempt=…`: finish a launch after signing in.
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
/// handle that does not match the attempt's game (404, so an attempt cannot be pointed at a different page).
pub async fn play_resume_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((number, name)): Path<(i64, String)>,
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
            "/login?next=/games/{number}/{}/play/resume?attempt={}",
            name.trim(),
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
    let Some((game, owner)) = binding else {
        // Expired or never issued: the same sentence the status page would give, because it is the same fact.
        return status_page_response(
            &state,
            locale,
            number,
            &name,
            &attempt,
            play::LaunchStatus::Expired,
        );
    };
    if owner != session.subject {
        return AppError::Forbidden.into_response();
    }
    let Some(detail) = read_number(&state, number).await else {
        return missing(&state, &headers, &format!("/games/{number}"));
    };
    if detail.id != game.into_inner() {
        return missing(&state, &headers, &game_path(detail.number, &detail.handle));
    }
    if let Some(refusal) = crate::routes::play::admit_launch(&state, &owner).await {
        return refusal;
    }
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        tracing::error!("server.base_url is not a usable launch origin");
        return AppError::Unavailable.into_response();
    };
    match play::mint(
        state.launch_codes.as_ref(),
        game,
        owner,
        &origin,
        state.now(),
    )
    .await
    {
        Ok(ticket) => {
            match state
                .launch_attempts
                .reissue(&attempt, ticket.code.hash(), state.now())
            {
                Ok(Some(previous)) => {
                    // The replaced link is still inside its minute, so it must stop admitting a launcher that kept
                    // it. Failing here is logged and not fatal: the resume itself has already minted the new code.
                    if let Err(error) = state.launch_codes.revoke(&previous).await {
                        tracing::warn!(error = %error, "a replaced launch code could not be revoked");
                    }
                }
                Ok(None) => {
                    tracing::error!("a resumed launch could not be reissued");
                    return AppError::Unavailable.into_response();
                }
                Err(error) => {
                    tracing::error!(error = %error, "a resumed launch could not be reissued");
                    return AppError::Unavailable.into_response();
                }
            }
            let view = PlayHandoffView {
                number: detail.number,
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
        play::LaunchStatus::Created => "games.play_waiting",
        play::LaunchStatus::Redeemed | play::LaunchStatus::Launching => "games.play_redeemed",
        play::LaunchStatus::Started => "games.play_started",
        play::LaunchStatus::Refused => "games.play_refused",
        play::LaunchStatus::NeedsSignIn => "games.play_signin",
        play::LaunchStatus::Expired => "games.play_expired",
        play::LaunchStatus::Unknown => "games.play_unknown",
    }
}

/// The Servers section: the document's two decisions, one fetch when both allow it, and never a sixth state.
///
/// **The order is the argument and it is the module's, not this function's.** `servers::section` decides `Hidden`
/// before `PlayOnThisPc` and both before any answer, so the fetch here only happens when a row could actually be
/// rendered: a `client` world has no server row (`R-LISTING-SCOPE`), a hidden or closed page shows nothing, and an
/// game that published no directory has nothing to ask. That last case is `NoDirectory` rather than
/// `Unanswered`, because a page that says "the directory did not answer" when nobody configured one is blaming a machine
/// that never spoke.
///
/// The fetch is `EgressClient`'s (`R-DIRECTORY-FETCH`): public names only, one resolution pinned, no redirects, a byte
/// cap and a three-second budget of the page's own rather than the directory's. Its failure is a word - `timeout` or
/// `refused` - which the template puts in `data-reason` so a drill can tell which one it got without matching prose.
async fn servers_for(state: &AppState, detail: &GameDetail) -> servers::Section {
    let hosting = if detail.host == "dedicated" {
        servers::Hosting::Dedicated
    } else {
        servers::Hosting::Client
    };
    let visibility = match detail.listing.as_str() {
        "unlisted" => servers::Visibility::Unlisted,
        "closed" => servers::Visibility::Closed,
        _ => servers::Visibility::Listed,
    };
    if hosting == servers::Hosting::Client
        || visibility != servers::Visibility::Listed
        || detail.directory.is_empty()
    {
        return servers::section(hosting, visibility, servers::Answer::NoDirectory);
    }
    let Ok(url) = url::Url::parse(&detail.directory) else {
        // The gate refused this at publish, so a row holding one was written by something else. It is still not "no
        // servers online": the page could not ask, and it says so.
        return servers::section(hosting, visibility, servers::Answer::Unanswered("bad-url"));
    };
    let answer = match state
        .egress
        .fetch_within(
            &url,
            servers::DIRECTORY_MAX_BYTES,
            std::time::Duration::from_secs(3),
        )
        .await
    {
        Ok(bytes) => match servers::parse_page(&bytes, state.now().saturating_mul(1_000)) {
            Ok(page) => servers::Answer::Page(page),
            Err(error) => {
                tracing::warn!(error = %error, game = %detail.handle, "a directory answered in a shape the page cannot read");
                servers::Answer::Unanswered("unreadable")
            }
        },
        Err(error) => {
            let reason = if error.to_string().contains("within") {
                "timeout"
            } else {
                "refused"
            };
            tracing::warn!(error = %error, game = %detail.handle, "a directory did not answer");
            servers::Answer::Unanswered(reason)
        }
    };
    servers::section(hosting, visibility, answer)
}

/// The row, when the handle is well formed and the game exists and is not removed.
async fn read_visible(state: &AppState, handle: &str, _headers: &HeaderMap) -> Option<GameDetail> {
    let handle = handle.trim();
    if !handle_ok(handle) {
        return None;
    }
    let db = state.db.as_ref()?;
    match PgGames::new(db.pool().clone()).find(handle).await {
        Ok(detail) => detail,
        Err(error) => {
            tracing::error!(error = %error, "game could not be read");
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
            tracing::error!(error = %error, "account could not be read for a game page");
            None
        }
    }
}

pub(crate) fn detail_view(
    detail: &GameDetail,
    csrf: Option<String>,
    owner: bool,
    servers: servers::Section,
) -> GameDetailView {
    let owner_link = MarketOwner {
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
    GameDetailView {
        number: detail.number,
        handle: detail.handle.clone(),
        owner: Some(owner_link),
        hidden: detail.moderation != "visible" && owner,
        published: detail.published_ms.map(day),
        created: day(detail.created_ms),
        bytes: detail.bytes.to_string(),
        documents: detail
            .documents
            .iter()
            .map(|document| GameDocumentRow {
                hash: document.hash.clone(),
                bytes: document.bytes.to_string(),
                committed: day(document.committed_ms),
            })
            .collect(),
        playable: playable(&detail.moderation),
        csrf,
        // Decided before the page was built, from the row's three published facts and at most one fetch
        // (`R-SERVERS-FROM-DIRECTORY`). A `client` world, a hidden listing and a game with no directory never
        // reach the network, and a directory that does not answer is its own state rather than "none online".
        servers,
    }
}

pub(crate) fn card_view(card: &crate::data::games::GameCard) -> GameCardView {
    GameCardView {
        href: game_path(card.number, &card.handle),
        handle: card.handle.clone(),
        owner: Some(MarketOwner {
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

fn missing(state: &AppState, headers: &HeaderMap, path: &str) -> Response {
    not_found_response(state, headers, Some(path))
}

/// The one spelling of a game's address. Every link the site mints goes through here, so a card, a page and a
/// redirect cannot disagree about where a game lives.
fn game_path(number: i64, handle: &str) -> String {
    format!("/games/{number}/{handle}")
}

/// The row, when the number names a live game.
async fn read_number(state: &AppState, number: i64) -> Option<GameDetail> {
    let db = state.db.as_ref()?;
    match PgGames::new(db.pool().clone()).find_number(number).await {
        Ok(detail) => detail,
        Err(error) => {
            tracing::error!(error = %error, "a game could not be read by its number");
            None
        }
    }
}

/// The body a claim carries.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateGameBody {
    /// The name to claim, as the creator typed it.
    pub handle: String,
}

/// `POST /v1/games`: claim a name for the signed-in account.
///
/// **This is the creator path's first step, and it did not exist.** A ticket names one game the caller owns
/// (`ticket_endpoint`), the head hangs off that game, and a player installs the head - so the chain is
/// account -> game -> head. The site could read all three and write the last two, and nothing ever wrote the
/// middle one: an account could sign up and still have no game to publish, which means the only installable
/// games were ones inserted by hand. The route closes the step rather than the chain: the handle's rules are the
/// column's own, the per-account ceiling is the storage ledger's, and a name already held is a conflict instead of a
/// second row sharing it.
///
/// Session and CSRF, because claiming a name is a thing done in a browser by a person: an editor holds a device
/// credential, and a device that could mint names could name them faster than a person could review them.
pub async fn create_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(db) = state.db.as_ref() else {
        return AppError::Unavailable.into_response();
    };
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a claim");
            return AppError::Unavailable.into_response();
        }
    };
    if crate::http::csrf::require(
        &state.csrf,
        &headers,
        token.hash().as_bytes(),
        None,
        state.now(),
    )
    .is_err()
    {
        return AppError::Forbidden.into_response();
    }
    let Ok(parsed) = serde_json::from_slice::<CreateGameBody>(&body) else {
        return AppError::BadRequest.into_response();
    };
    let handle = parsed.handle.trim().to_ascii_lowercase();
    let accounts = Accounts::new(db.pool().clone());
    let account = match accounts.find_by_pseudonym(session.subject.as_str()).await {
        Ok(Some(account)) => account,
        Ok(None) => return AppError::Unauthorized.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for a claim");
            return AppError::Unavailable.into_response();
        }
    };
    match PgGames::new(db.pool().clone())
        .create(account.id, &handle, state.now())
        .await
    {
        Ok(CreateOutcome::Created { id, number }) => (
            StatusCode::CREATED,
            Json(json!({
                "handle": handle,
                "id": id,
                "number": number,
                "url": format!("/games/{number}/{handle}"),
            })),
        )
            .into_response(),
        Ok(CreateOutcome::Taken) => (
            StatusCode::CONFLICT,
            Json(json!({ "cause": "that name is already taken" })),
        )
            .into_response(),
        Ok(CreateOutcome::OverLimit { limit }) => (
            StatusCode::CONFLICT,
            Json(json!({ "cause": format!("an account holds at most {limit} games") })),
        )
            .into_response(),
        Ok(CreateOutcome::Invalid) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "cause": "a name is 3 to 32 characters: lower-case letters, digits, dash or underscore, and it starts with a letter or digit" })),
        )
            .into_response(),
        Err(error) => {
            tracing::error!(error = %error, "a claim could not be written");
            AppError::Unavailable.into_response()
        }
    }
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
