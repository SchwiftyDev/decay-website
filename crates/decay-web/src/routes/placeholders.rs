//! Paths whose real page does not exist yet.
//!
//! A numeric game path used to redirect to `/games/{id}/placeholder-game-name`, which named a game nobody published.
//! There is no game page until the catalogue serves one (D10), so the path answers a real 404 with the site's own
//! error page: a missing page is a fact, and a fabricated name is not.
//!
//! User profiles are not here: `/users/...` is rendered from the account row in [`crate::routes::profile`].

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;

use crate::app::AppState;
use crate::routes::not_found;

/// A numeric game path, which has no page yet.
pub async fn game(
    State(state): State<AppState>,
    Path(id): Path<u64>,
    headers: HeaderMap,
) -> Response {
    let path = format!("/games/{id}");
    not_found::not_found_response(&state, &headers, Some(&path))
}
