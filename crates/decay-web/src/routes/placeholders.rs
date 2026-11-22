//! Canonical redirects for paths whose name the catalogue has not resolved yet.
//!
//! User profiles are not here: `/users/...` is rendered from the account row in [`crate::routes::profile`].
//!
//! @requirements F-02

use axum::extract::Path;
use axum::response::Redirect;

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
    async fn numeric_game_path_redirects_to_the_placeholder_game_name() {
        let response = game(Path(1)).await.into_response();
        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/games/1/placeholder-game-name"
        );
    }
}
