//! Development-only fault injection, for the surface-state lane's `error` state.
//!
//! A surface's `error` state is the 5xx it renders, and nothing in the product can be made to
//! fail on demand: the lane could only record that state if the origin could be asked to fail.
//! This middleware answers 503 for the exact paths in `fault_paths`, and only outside
//! production — `Settings::validate` refuses to load a production configuration that sets the
//! list at all, so the switch cannot arm itself in a deployment.
//!
//! It is intentionally not a route: nothing a client sends can turn it on, and it reads one
//! config field that no deployment carries.
//!
//! @requirements F-15

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::AppState;
use crate::config::Environment;
use crate::error::AppError;

/// Answer 503 for a configured path, outside production only.
pub async fn inject(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if state.settings.server.environment == Environment::Production
        || state.settings.fault_paths.is_empty()
    {
        return next.run(request).await;
    }
    let path = request.uri().path();
    if state.settings.fault_paths.iter().any(|fault| fault == path) {
        tracing::warn!(path = %path, "fault injected for the surface-state lane");
        return AppError::Unavailable.into_response();
    }
    next.run(request).await
}
