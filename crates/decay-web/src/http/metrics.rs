//! Request metrics middleware.
//!
//! Records method and status class only. The path, query, client address and
//! account are deliberately absent from every label.
//!
//! @requirements F-16

use std::time::Instant;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;

use crate::app::AppState;

/// Measure one request.
pub async fn record(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let Some(metrics) = state.metrics.clone() else {
        return next.run(request).await;
    };
    let method = request.method().clone();
    let started = Instant::now();
    metrics.in_flight(1.0);
    let response = next.run(request).await;
    metrics.in_flight(-1.0);
    metrics.observe_request(&method, response.status(), started.elapsed());
    response
}
