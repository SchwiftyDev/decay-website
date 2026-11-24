//! `/character` and `/v1/character` (D3): the editor shell and the saved look record.
//!
//! The page is still the shell D7 replaces; the API beside it is real. A signed-in account reads its active look and
//! writes a new one with the revision it last saw. An unchanged save writes no revision, and a stale
//! `expected_revision` answers 409 with the revision that is actually current, which is what makes two tabs produce a
//! refusal instead of a lost edit.
//!
//! The write is JSON with a session cookie, not a form: the engine and the editor island both speak this shape, and
//! the canonical bytes the server hashes are exactly the bytes the client sent (reordered keys are normalized, floats
//! are refused). Validation lives in [`crate::data::avatar`], so the refusal names the channel, the entry and the
//! field rather than a generic 400.
//!
//! @requirements F-02, F-26

use axum::Json;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::avatar::{AssetPin, FIT_CHANNELS, Look, LookRefusal, SaveOutcome, TINT_CHANNELS};
use crate::error::AppError;
use crate::i18n::Locale;
use crate::routes::device::{current_session_checked, locale as request_locale};
use crate::templates::{CharacterBody, CharacterView, character_editor_page};

/// Query values the character page reads.
#[derive(Debug, Deserialize)]
pub struct CharacterQuery {
    /// Set by the redirect after a save.
    saved: Option<String>,
}

/// Render the character editor. A signed-in person sees the form; everyone else is offered sign-in.
pub async fn character(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CharacterQuery>,
) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let saved = query.saved.as_deref().is_some_and(|value| value == "1");
    let mut csrf = None;
    let mut account = None;
    if let Ok(Some((token, session))) = current_session_checked(&state, &headers).await {
        csrf = state.csrf.issue(token.hash().as_bytes(), state.now()).ok();
        account = account_id(&state, &session).await;
    }
    let view = match build_view(&state, account, csrf, None, saved).await {
        Ok(view) => view,
        Err(response) => return response,
    };
    render_page(&state, locale, &view, StatusCode::OK)
}

/// One body option, ready for the form.
fn body_options(worn: &AssetPin) -> Vec<CharacterBody> {
    let mut out: Vec<CharacterBody> = crate::cli::first_party_bodies()
        .into_iter()
        .map(|(id, title)| CharacterBody {
            value: format!("{id}@1"),
            label: title.to_owned(),
        })
        .collect();
    let current = format!("{}@{}", worn.asset, worn.version);
    if !out.iter().any(|body| body.value == current) {
        out.push(CharacterBody {
            label: current.clone(),
            value: current,
        });
    }
    out
}

/// The record as the form shows it, without a database read.
fn view_of(
    look: &Look,
    revision: u32,
    csrf: Option<String>,
    message: Option<String>,
    saved: bool,
) -> CharacterView {
    CharacterView {
        csrf,
        body: format!("{}@{}", look.body.asset, look.body.version),
        bodies: body_options(&look.body),
        fit: FIT_CHANNELS
            .iter()
            .map(|channel| {
                (
                    (*channel).to_owned(),
                    look.fit.get(*channel).copied().unwrap_or(1_000),
                )
            })
            .collect(),
        tint: TINT_CHANNELS
            .iter()
            .map(|channel| {
                (
                    (*channel).to_owned(),
                    look.tint.get(*channel).cloned().unwrap_or_default(),
                )
            })
            .collect(),
        revision,
        message,
        saved,
    }
}

/// The account id behind a session, or `None` when the deployment has no database to look it up in.
async fn account_id(state: &AppState, session: &crate::auth::session::Session) -> Option<Uuid> {
    let db = state.db.as_ref()?;
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => Some(account.id),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for /character");
            None
        }
    }
}

/// Load the active look and build the form state.
async fn build_view(
    state: &AppState,
    account: Option<Uuid>,
    csrf: Option<String>,
    message: Option<String>,
    saved: bool,
) -> std::result::Result<CharacterView, Response> {
    let stored = match account {
        Some(id) => match state.avatars.load(id).await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::error!(error = %error, "saved look could not be read for /character");
                return Err(AppError::Unavailable.into_response());
            }
        },
        None => None,
    };
    let (look, revision) =
        stored.map_or_else(|| (default_look(), 0), |saved| (saved.look, saved.revision));
    Ok(view_of(&look, revision, csrf, message, saved))
}

/// The smallest look a signed-out visitor is shown: the first first-party body.
fn default_look() -> Look {
    let asset = crate::cli::first_party_bodies()
        .first()
        .map_or(Uuid::nil(), |(id, _)| *id);
    Look::new(AssetPin { asset, version: 1 })
}

fn render_page(
    state: &AppState,
    locale: Locale,
    view: &CharacterView,
    status: StatusCode,
) -> Response {
    let page = character_editor_page(locale, &state.i18n, &state.asset_urls, view).into_string();
    let mut response = (status, Html(page)).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(csrf) = view.csrf.as_deref()
        && let Ok(cookie) = state.csrf.cookie(csrf)
    {
        response_headers.insert(header::SET_COOKIE, cookie);
    }
    response
}

/// The character form. Every fit and tint field is optional so an omitted one is a named default rather than a
/// generic 400 from the extractor.
#[derive(Debug, Deserialize)]
pub struct CharacterForm {
    /// Session-bound CSRF token.
    pub csrf_token: String,
    /// The revision the form was rendered from; empty means "write regardless".
    #[serde(default)]
    pub expected_revision: String,
    /// The body, as `uuid@version`.
    pub body: String,
    /// `height` per-mille.
    #[serde(default, rename = "fit.height")]
    pub fit_height: Option<String>,
    /// `width` per-mille.
    #[serde(default, rename = "fit.width")]
    pub fit_width: Option<String>,
    /// `depth` per-mille.
    #[serde(default, rename = "fit.depth")]
    pub fit_depth: Option<String>,
    /// `head` per-mille.
    #[serde(default, rename = "fit.head")]
    pub fit_head: Option<String>,
    /// `shoulder` per-mille.
    #[serde(default, rename = "fit.shoulder")]
    pub fit_shoulder: Option<String>,
    /// `hip` per-mille.
    #[serde(default, rename = "fit.hip")]
    pub fit_hip: Option<String>,
    /// `arm` per-mille.
    #[serde(default, rename = "fit.arm")]
    pub fit_arm: Option<String>,
    /// `leg` per-mille.
    #[serde(default, rename = "fit.leg")]
    pub fit_leg: Option<String>,
    /// `torso` per-mille.
    #[serde(default, rename = "fit.torso")]
    pub fit_torso: Option<String>,
    /// `skin` tint, empty for none.
    #[serde(default, rename = "tint.skin")]
    pub tint_skin: Option<String>,
    /// `hair` tint, empty for none.
    #[serde(default, rename = "tint.hair")]
    pub tint_hair: Option<String>,
    /// `eyes` tint, empty for none.
    #[serde(default, rename = "tint.eyes")]
    pub tint_eyes: Option<String>,
}

/// Save the form's body, proportions and tints, keeping the wardrobe the record already carries.
pub async fn character_save_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<CharacterForm>,
) -> Response {
    let locale = request_locale(&state, &headers);
    let (token, session) = match current_session_checked(&state, &headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Redirect::to("/login").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for a character save");
            return AppError::Unavailable.into_response();
        }
    };
    if !state
        .csrf
        .verify(&form.csrf_token, token.hash().as_bytes(), state.now())
    {
        return Redirect::to("/character").into_response();
    }
    let Some(account) = account_id(&state, &session).await else {
        return Redirect::to("/login").into_response();
    };
    let stored = match state.avatars.load(account).await {
        Ok(stored) => stored,
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be read for a character save");
            return AppError::Unavailable.into_response();
        }
    };
    let (mut look, revision) =
        stored.map_or_else(|| (default_look(), 0), |saved| (saved.look, saved.revision));
    let csrf = state.csrf.issue(token.hash().as_bytes(), state.now()).ok();
    if let Err(message) = apply_form(&mut look, &form) {
        let view = view_of(&look, revision, csrf, Some(message), false);
        return render_page(&state, locale, &view, StatusCode::BAD_REQUEST);
    }
    if let Err(refusal) = look.validate() {
        let view = view_of(&look, revision, csrf, Some(refusal.to_string()), false);
        return render_page(&state, locale, &view, StatusCode::BAD_REQUEST);
    }
    let expected = form.expected_revision.trim().parse::<u32>().ok();
    match state
        .avatars
        .save(account, &look, expected, state.now())
        .await
    {
        Ok(SaveOutcome::Saved { .. }) => Redirect::to("/character?saved=1").into_response(),
        Ok(SaveOutcome::Conflict { current }) => {
            let message = state.i18n.format(
                locale,
                "character.editor.conflict",
                &[("current", &current.to_string())],
            );
            let view = view_of(&look, revision, csrf, Some(message), false);
            render_page(&state, locale, &view, StatusCode::CONFLICT)
        }
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be written for a character save");
            AppError::Unavailable.into_response()
        }
    }
}

/// Apply the form's values to the record. A field that cannot be read is a refusal naming it, never a silent default.
fn apply_form(look: &mut Look, form: &CharacterForm) -> std::result::Result<(), String> {
    look.body = parse_pin(&form.body)?;
    let fit = [
        ("height", &form.fit_height),
        ("width", &form.fit_width),
        ("depth", &form.fit_depth),
        ("head", &form.fit_head),
        ("shoulder", &form.fit_shoulder),
        ("hip", &form.fit_hip),
        ("arm", &form.fit_arm),
        ("leg", &form.fit_leg),
        ("torso", &form.fit_torso),
    ];
    for (channel, value) in fit {
        let text = value.as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() {
            look.fit.remove(channel);
            continue;
        }
        let parsed: u32 = text
            .parse()
            .map_err(|_| format!("fit.{channel} is not a whole number of per-mille"))?;
        look.fit.insert(channel.to_owned(), parsed);
    }
    for (channel, value) in [
        ("skin", &form.tint_skin),
        ("hair", &form.tint_hair),
        ("eyes", &form.tint_eyes),
    ] {
        let text = value.as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() {
            look.tint.remove(channel);
            continue;
        }
        look.tint.insert(channel.to_owned(), text.to_owned());
    }
    Ok(())
}

/// Read the body value the form posts: `uuid@version` and nothing else.
fn parse_pin(text: &str) -> std::result::Result<AssetPin, String> {
    let Some((id, version)) = text.split_once('@') else {
        return Err("body must be an asset id and a version, like <uuid>@1".to_owned());
    };
    let asset =
        Uuid::parse_str(id.trim()).map_err(|_| format!("body {id:?} is not an asset id"))?;
    let version: u32 = version
        .trim()
        .parse()
        .map_err(|_| format!("body version {version:?} is not a whole number"))?;
    Ok(AssetPin { asset, version })
}

/// The body `POST /v1/character` accepts.
#[derive(Debug, Deserialize)]
pub struct SaveBody {
    /// The whole record, in the canonical schema.
    pub look: serde_json::Value,
    /// The revision the caller last saw. Absent means "write regardless".
    #[serde(default)]
    pub expected_revision: Option<u32>,
}

/// Read the signed-in account's active look.
pub async fn record_endpoint(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match account_for(&state, &headers).await {
        Ok(account) => account,
        Err(response) => return response,
    };
    match state.avatars.load(account).await {
        Ok(Some(saved)) => {
            let canonical = saved.look.to_canonical();
            let look = serde_json::from_str::<serde_json::Value>(&canonical)
                .unwrap_or(serde_json::Value::Null);
            json_response(
                StatusCode::OK,
                json!({
                    "revision": saved.revision,
                    "hash": saved.hash,
                    "look": look,
                    "canonical": canonical,
                }),
            )
        }
        Ok(None) => json_response(
            StatusCode::OK,
            json!({ "revision": 0, "hash": null, "look": null, "canonical": null }),
        ),
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be read");
            AppError::Unavailable.into_response()
        }
    }
}

/// Write the signed-in account's active look.
pub async fn save_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SaveBody>,
) -> Response {
    let account = match account_for(&state, &headers).await {
        Ok(account) => account,
        Err(response) => return response,
    };
    let text = serde_json::to_string(&body.look).unwrap_or_default();
    let look = match Look::from_json(&text) {
        Ok(look) => look,
        Err(refusal) => {
            let (status, answer) = refusal_answer(&refusal);
            return json_response(status, answer);
        }
    };
    match state
        .avatars
        .save(account, &look, body.expected_revision, state.now())
        .await
    {
        Ok(outcome) => {
            let (status, answer) = save_answer(&outcome, body.expected_revision);
            json_response(status, answer)
        }
        Err(error) => {
            tracing::error!(error = %error, "saved look could not be written");
            AppError::Unavailable.into_response()
        }
    }
}

/// The account behind the session. The look tables are keyed by the account id, so a run without a database cannot
/// answer this endpoint honestly; it says so instead of inventing an identity.
async fn account_for(state: &AppState, headers: &HeaderMap) -> std::result::Result<Uuid, Response> {
    let (_, session) = match current_session_checked(state, headers).await {
        Ok(Some(found)) => found,
        Ok(None) => return Err(AppError::Unauthorized.into_response()),
        Err(error) => {
            tracing::error!(error = %error, "session could not be read for /v1/character");
            return Err(AppError::Unavailable.into_response());
        }
    };
    let Some(db) = state.db.as_ref() else {
        return Err(AppError::Unavailable.into_response());
    };
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => Ok(account.id),
        Ok(None) => Err(AppError::Unauthorized.into_response()),
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for /v1/character");
            Err(AppError::Unavailable.into_response())
        }
    }
}

fn save_answer(outcome: &SaveOutcome, expected: Option<u32>) -> (StatusCode, serde_json::Value) {
    match outcome {
        SaveOutcome::Saved {
            revision,
            hash,
            changed,
        } => (
            StatusCode::OK,
            json!({ "revision": revision, "hash": hash, "changed": changed }),
        ),
        SaveOutcome::Conflict { current } => (
            StatusCode::CONFLICT,
            json!({
                "error": "revision_conflict",
                "current": current,
                "expected": expected,
            }),
        ),
    }
}

fn refusal_answer(refusal: &LookRefusal) -> (StatusCode, serde_json::Value) {
    (
        StatusCode::BAD_REQUEST,
        json!({ "error": "look_refused", "detail": refusal.to_string() }),
    )
}

fn json_response(status: StatusCode, body: serde_json::Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f26_a_stale_edit_answers_409_and_names_the_current_revision() {
        let (status, body) = save_answer(&SaveOutcome::Conflict { current: 4 }, Some(3));
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "revision_conflict");
        assert_eq!(body["current"], 4);
        assert_eq!(body["expected"], 3);

        let (status, body) = save_answer(
            &SaveOutcome::Saved {
                revision: 5,
                hash: "ab".repeat(32),
                changed: true,
            },
            Some(4),
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["revision"], 5);
        assert_eq!(body["changed"], true);
    }

    #[test]
    fn a_body_field_must_be_an_id_and_a_version() {
        let pin = parse_pin("a490f43d-da33-5de0-b034-77db16c78a71@2").expect("a body pin");
        assert_eq!(pin.version, 2);
        assert!(
            parse_pin("assets/models/player/body_a.glb")
                .unwrap_err()
                .contains("like <uuid>@1")
        );
        assert!(
            parse_pin("not-a-uuid@1")
                .unwrap_err()
                .contains("is not an asset id")
        );
        assert!(
            parse_pin("a490f43d-da33-5de0-b034-77db16c78a71@x")
                .unwrap_err()
                .contains("is not a whole number")
        );
    }

    #[test]
    fn f26_a_refused_look_names_the_channel_it_could_not_accept() {
        let refusal = LookRefusal::UnknownChannel("cape".to_owned());
        let (status, body) = refusal_answer(&refusal);
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "look_refused");
        assert!(
            body["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("cape"))
        );
        assert!(!format!("{refusal:?}").contains("panicked"));
    }
}
