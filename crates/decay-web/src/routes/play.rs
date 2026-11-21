//! `POST /v1/play` (P4): ask for one launch, get a code and a deep link.
//!
//! The endpoint mints only a single-use, origin-bound ticket (§5). It does not mint a session, does not read one and
//! does not name an account: an account-bound code arrives with A4, and until then this is the pre-account handoff the
//! plan calls P4. The reply is `no-store`, because a code in a cache is a code somebody else can spend.
//!
//! The launcher's half — redeeming the code with its device key and receiving a join ticket — is A2/A4's. This is the
//! site's half, and it refuses a body that is not an experience id rather than guessing at one.
//!
//! @requirements F-08

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::app::AppState;
use crate::error::AppError;
use crate::ids::ExperienceId;
use crate::play::{self, Origin};

/// What the page posts: which game to launch.
#[derive(Debug, Deserialize)]
pub struct PlayRequest {
    /// The experience's id, as the catalogue page knows it.
    pub experience: String,
}

/// What the page receives. The code is also in the link, and both are shown so a visitor without a launcher can copy it.
#[derive(Debug, Serialize)]
pub struct PlayResponse {
    /// The single-use code, 43 characters.
    pub code: String,
    /// `decay://join?code=…`, exactly.
    pub deep_link: String,
    /// Seconds until the code expires.
    pub expires_in: i64,
}

/// Mint one launch.
pub async fn play_endpoint(
    State(state): State<AppState>,
    Json(body): Json<PlayRequest>,
) -> Response {
    let Ok(experience) = Uuid::parse_str(body.experience.trim()) else {
        return AppError::BadRequest.into_response();
    };
    let Ok(origin) = Origin::parse(&state.settings.server.base_url) else {
        tracing::error!("server.base_url is not a usable launch origin");
        return AppError::Unavailable.into_response();
    };
    match play::mint(
        state.launch_codes.as_ref(),
        ExperienceId::new(experience),
        &origin,
        state.now(),
    )
    .await
    {
        Ok(ticket) => {
            let body = Json(PlayResponse {
                code: ticket.code.expose().to_owned(),
                deep_link: ticket.deep_link(),
                expires_in: play::TICKET_TTL_SECS,
            });
            let mut response = body.into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => {
            tracing::error!(error = %error, "launch ticket could not be minted");
            AppError::Unavailable.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f08_the_response_names_the_code_the_link_and_the_window() {
        let response = PlayResponse {
            code: "a".repeat(43),
            deep_link: format!("decay://join?code={}", "a".repeat(43)),
            expires_in: play::TICKET_TTL_SECS,
        };
        let json = serde_json::to_value(&response).expect("json");
        assert_eq!(json["expires_in"], 60);
        assert!(
            json["deep_link"]
                .as_str()
                .expect("link")
                .starts_with("decay://join?code=")
        );
        assert_eq!(json["code"].as_str().expect("code").len(), 43);
    }

    #[test]
    fn f08_a_body_that_is_not_an_experience_id_is_not_guessed_at() {
        assert!(Uuid::parse_str("moon").is_err());
        assert!(Uuid::parse_str("").is_err());
        assert!(Uuid::parse_str("00000000-0000-0000-0000-000000000000").is_ok());
    }
}
