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
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::avatar::{Look, LookRefusal, SaveOutcome};
use crate::error::AppError;
use crate::routes::device::current_session_checked;
use crate::templates::{CharacterTab, character_page};

/// Optional character catalog tab selection.
#[derive(Debug, Deserialize)]
pub struct CharacterQuery {
    /// The selected tab; unknown values fall back to Hair.
    tab: Option<String>,
}

/// Render the character editor shell.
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
    let tab = CharacterTab::from_query(query.tab.as_deref());
    let page = character_page(locale, &state.i18n, &state.asset_urls, tab).into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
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
