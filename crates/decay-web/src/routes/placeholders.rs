//! Canonical redirects for numeric placeholder resource paths.
//!
//! @requirements F-02

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::error::AppError;
use crate::ids::Pseudonym;
use crate::templates::{ProfileTab, profile_page};

/// Send a numeric user path to its canonical placeholder username.
pub async fn user(Path(id): Path<u64>) -> Redirect {
    Redirect::permanent(&format!("/users/{id}/placeholder-username"))
}

/// Optional profile tab selection.
#[derive(Debug, Deserialize)]
pub struct ProfileQuery {
    /// The selected tab; unknown values fall back to About.
    tab: Option<String>,
}

/// The id treated as the signed-in user until authentication supplies one.
pub const SELF_USER_ID: u64 = 1;

/// Render a placeholder user profile.
///
/// Until accounts are wired, every user gets the same shell while id
/// [`SELF_USER_ID`] gets the edit action. The username must still be a valid
/// platform pseudonym.
pub async fn profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, username)): Path<(u64, String)>,
    Query(query): Query<ProfileQuery>,
) -> Response {
    let Ok(username) = Pseudonym::parse(&username) else {
        return AppError::BadRequest.into_response();
    };
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let tab = ProfileTab::from_query(query.tab.as_deref());
    let page = profile_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        id,
        username.as_str(),
        id == SELF_USER_ID,
        tab,
    )
    .into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Send a numeric game path to its canonical placeholder game name.
pub async fn game(Path(id): Path<u64>) -> Redirect {
    Redirect::permanent(&format!("/games/{id}/placeholder-game-name"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;

    #[tokio::test]
    async fn numeric_user_path_redirects_to_the_placeholder_username() {
        let response = user(Path(1)).await.into_response();
        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/users/1/placeholder-username"
        );
    }

    #[tokio::test]
    async fn numeric_game_path_redirects_to_the_placeholder_game_name() {
        let response = game(Path(1)).await.into_response();
        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/games/1/placeholder-game-name"
        );
    }
}
